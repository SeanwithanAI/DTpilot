//! `dtpilot relearn --from FOLDER… --runs DIR --out DIR`: the panel's "learn from my changes". Learns the owner's taste again from every photo they graded in darktable, dtpilot
//! or not, duplicates included, and from the settings they changed on dtpilot's results. What was
//! learned from a photo stays when the photo cannot be found (an archive that is offline). The new
//! taste replaces `taste.json` in --out only if it comes closer to the owner's edits, each checked
//! with that photo left out; the old one goes to the dated backup folder. Reads only; writes inside --out.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use pe_analyze::analyze;
use pe_autopilot::sidecar::plan_sidecar;
use pe_autopilot::{Run, StyleLibrary, decide};
use pe_darktable::runner::{Darktable, RenderRequest};
use pe_darktable::write::disable_modules;
use pe_metrics::{LinearImage, compare};
use pe_output::{BACKUP_PREFIX, InputSnapshot, Output, WORK_DIR, iso_utc, sha256_file};
use pe_report::relearn::{Checked, RELEARN_REPORT, Relearned, render_relearned};
use pe_taste::changes::changes;
use pe_taste::{PastEdit, Sample, Taste};
use serde::{Deserialize, Serialize};

use crate::autopilot::{DECISIONS_FILE, FROZEN_CONFIG};
use crate::evaluate::GEOMETRY;
use crate::suggest::versions_in;
use crate::taste::{TASTE_FILE, find_edits, summary};

const MEMORY: &str = "learned/memory.json";
const WORK: &str = "relearn";
/// Photos the check renders: the newest edits first (half), then older ones evenly.
const CHECKED: usize = 12;
/// Longest edge of the check's renders.
const EDGE: u32 = 400;
/// How much closer (mean CIEDE2000) the new taste must come to replace the old one.
const CLOSER: f64 = 0.01;
/// Fewer graded photos than this say little about a taste.
const FEWEST: usize = 3;

pub struct Options<'a> {
    pub from: &'a [PathBuf],
    /// The folder with the panel's runs.
    pub runs: Option<&'a Path>,
    pub out: &'a Path,
    pub styles: &'a [PathBuf],
    pub beside_darktable: bool,
}

/// One edit learned from, kept with its sidecar so that it outlives the files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Remembered {
    raw: PathBuf,
    /// The sidecar's file name.
    name: String,
    sidecar: String,
    /// dtpilot's own sidecar, when the owner changed one of its results.
    dtpilot: Option<String>,
}

/// A RAW's size, modification time (ns) and checksum: read once, unless the file changes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Known {
    len: u64,
    modified: u128,
    sha256: String,
}

type Edits = BTreeMap<String, Remembered>;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Memory {
    known: BTreeMap<PathBuf, Known>,
    /// By the RAW's checksum, so a moved photo is the same photo and a copy counts once.
    edits: Edits,
    /// The edits `taste.json` was learned from, and that file's checksum.
    adopted: Edits,
    taste_sha256: String,
}

fn stamp(path: &Path) -> Result<(u64, u128)> {
    let meta =
        std::fs::metadata(path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok((meta.len(), nanoseconds(meta.modified()?)))
}

fn nanoseconds(time: SystemTime) -> u128 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

/// The edit without what is dtpilot's: `None` when nothing is left to learn from.
fn own_part(edit: &Remembered) -> Result<Option<PastEdit>> {
    let mut past = PastEdit::parse(&edit.name, &edit.sidecar)?;
    if let Some(dtpilot) = &edit.dtpilot {
        past.keep_changed(&changes(dtpilot, &edit.sidecar)?);
    }
    Ok(past.edited.then_some(past))
}

/// A result of dtpilot: its sidecar, and whether it has a look or a feeling.
struct Made {
    sidecar: String,
    look: bool,
}

/// dtpilot's results in the runs folder, by the RAW's checksum. Unreadable runs are left out.
fn results(runs: &Path) -> BTreeMap<String, Vec<Made>> {
    let mut out: BTreeMap<String, Vec<Made>> = BTreeMap::new();
    let folders = std::fs::read_dir(runs).into_iter().flatten().flatten();
    for folder in folders.map(|e| e.path()) {
        for version in versions_in(&folder) {
            if let Ok(sidecar) = std::fs::read_to_string(&version.sidecar) {
                out.entry(version.sha256).or_default().push(Made {
                    sidecar,
                    look: version.look,
                });
            }
        }
        let Ok(bytes) = std::fs::read(folder.join(DECISIONS_FILE)) else {
            continue;
        };
        let Ok(run) = serde_json::from_slice::<Run>(&bytes) else {
            continue;
        };
        for photo in run.photos {
            let Some(relative) = &photo.sidecar else {
                continue;
            };
            if let Ok(sidecar) = std::fs::read_to_string(folder.join(relative)) {
                out.entry(photo.sha256).or_default().push(Made {
                    sidecar,
                    look: photo.look.is_some(),
                });
            }
        }
    }
    out
}

/// What one sidecar teaches.
enum Lesson {
    Edit(Remembered),
    /// Why it teaches nothing; `true` when worth telling.
    Nothing(&'static str, bool),
}

fn lesson(sidecar: &Path, raw: &Path, made: &[Made]) -> Result<Lesson> {
    let text = std::fs::read_to_string(sidecar)
        .with_context(|| format!("cannot read {}", sidecar.display()))?;
    let name = sidecar
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let past = PastEdit::parse(&name, &text)?;
    let mut edit = Remembered {
        raw: raw.to_path_buf(),
        name,
        sidecar: text,
        dtpilot: None,
    };
    if !past.by_dtpilot {
        return Ok(if past.edited {
            Lesson::Edit(edit)
        } else {
            Lesson::Nothing("not graded", false)
        });
    }
    // The run it came from: the one with the fewest differences.
    let mut nearest: Option<(usize, &Made)> = None;
    for m in made {
        let n = changes(&m.sidecar, &edit.sidecar)?.len();
        if nearest.is_none_or(|(least, _)| n < least) {
            nearest = Some((n, m));
        }
    }
    Ok(match nearest {
        None => Lesson::Nothing("dtpilot's result, but its run is gone", true),
        Some((0, _)) => Lesson::Nothing("dtpilot's result as it was", false),
        // Its tag tells even when so much was changed since that another result is nearer.
        Some((_, m)) if m.look || past.look => Lesson::Nothing(
            "made with a look or for a feeling, which is not your usual edit",
            true,
        ),
        Some((_, m)) => {
            edit.dtpilot = Some(m.sidecar.clone());
            if own_part(&edit)?.is_some() {
                Lesson::Edit(edit)
            } else {
                Lesson::Nothing("dtpilot's result with only the framing changed", false)
            }
        }
    })
}

/// The photos to check on: up to half from the new edits, the rest evenly from the others.
fn to_check(new: &[String], old: &[String]) -> Vec<String> {
    let mut out: Vec<String> = new.iter().take(CHECKED / 2).cloned().collect();
    let left = CHECKED - out.len();
    let step = old.len().div_ceil(left).max(1);
    out.extend(old.iter().step_by(step).cloned());
    out
}

pub fn run(options: &Options) -> Result<String> {
    ensure!(
        !options.from.is_empty(),
        "give at least one folder (--from)"
    );
    let mut report = String::new();
    let mut folders = Vec::new();
    for folder in options.from {
        match pe_core::places::resolve(folder) {
            Ok(f) if f.is_dir() => folders.push(f),
            _ => writeln!(
                report,
                "not reachable now: {} (what was learned from it stays)",
                folder.display()
            )?,
        }
    }
    let mut protected = folders.clone();
    // The panel exports the used styles into its runs folder, which is inside the output folder:
    // dtpilot's own files. Every other styles folder is protected, and photo folders always are.
    let own = pe_core::places::resolve(options.out).ok();
    protected.extend(
        options
            .styles
            .iter()
            .filter(|s| match (&own, pe_core::places::resolve(s)) {
                (Some(own), Ok(s)) => s == *own || !s.starts_with(own),
                _ => true,
            })
            .cloned(),
    );
    let output = Output::open(options.out, &protected)?;
    let taste_path = output.root().join(TASTE_FILE);
    let memory_path = output.root().join(WORK_DIR).join(MEMORY);
    let mut memory: Memory = match std::fs::read(&memory_path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("cannot understand {}", memory_path.display()))?,
        Err(_) => Memory::default(),
    };

    let mut pairs = Vec::new();
    for folder in &folders {
        let found = find_edits(folder)?;
        if found.is_empty() {
            writeln!(
                report,
                "no edits in {} now (what was learned from it stays)",
                folder.display()
            )?;
        }
        pairs.extend(found);
    }
    pairs.sort();
    pairs.dedup();

    // Read each RAW only when it is new or changed; the others only have to stay as they are.
    let mut raws: Vec<PathBuf> = pairs.iter().map(|(_, raw)| raw.clone()).collect();
    raws.dedup();
    raws.sort();
    raws.dedup();
    let mut before = BTreeMap::new();
    for raw in &raws {
        match stamp(raw) {
            Ok(stamp) => {
                before.insert(raw.clone(), stamp);
            }
            Err(_) if !raw.exists() => {}
            Err(error) => return Err(error),
        }
    }
    raws.retain(|raw| before.contains_key(raw));
    let mut inputs: Vec<PathBuf> = raws
        .iter()
        .filter(|raw| {
            let (len, modified) = before[*raw];
            !memory
                .known
                .get(*raw)
                .is_some_and(|k| k.len == len && k.modified == modified)
        })
        .cloned()
        .collect();
    let new_raws = inputs.clone();
    if !options.beside_darktable {
        // An open darktable may save a sidecar at any time.
        inputs.extend(pairs.iter().map(|(sidecar, _)| sidecar.clone()));
    }
    let snapshot = InputSnapshot::take_present(&inputs)?;
    for raw in &new_raws {
        let (len, modified) = before[raw];
        let Some(sha256) = snapshot.sha256(raw).map(str::to_owned) else {
            // Moved away since; it is learned from where it is next time.
            before.remove(raw);
            continue;
        };
        memory.known.insert(
            raw.clone(),
            Known {
                len,
                modified,
                sha256,
            },
        );
    }

    // Kept even if the run is stopped, so the next one does not read every RAW again.
    output.write_work(MEMORY, &serde_json::to_vec(&memory)?)?;
    pairs.retain(|(sidecar, raw)| before.contains_key(raw) && sidecar.exists());

    // What each photo teaches: its newest edit of the owner's.
    let made = options.runs.map(results).unwrap_or_default();
    let mut newest: BTreeMap<String, (SystemTime, Remembered)> = BTreeMap::new();
    let mut seen: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut told = Vec::new();
    for (sidecar, raw) in &pairs {
        let sha = memory.known[raw].sha256.clone();
        seen.entry(sha.clone()).or_default();
        let results = made.get(&sha).map_or(&[][..], Vec::as_slice);
        match lesson(sidecar, raw, results) {
            Ok(Lesson::Edit(edit)) => {
                let Ok(time) = std::fs::metadata(sidecar).and_then(|m| m.modified()) else {
                    continue; // moved away just now
                };
                if newest.get(&sha).is_none_or(|(t, _)| time > *t) {
                    newest.insert(sha, (time, edit));
                }
            }
            Ok(Lesson::Nothing(why, tell)) => {
                if tell {
                    told.push(format!("{}: {why}", sidecar.display()));
                }
            }
            Err(error) => told.push(format!("{}: {error:#}", sidecar.display())),
        }
    }
    let away = memory
        .edits
        .keys()
        .filter(|s| !seen.contains_key(*s))
        .count();
    memory.edits.retain(|sha, _| !seen.contains_key(sha));
    memory
        .edits
        .extend(newest.into_iter().map(|(sha, (_, edit))| (sha, edit)));

    let mut open_config = None;
    let mut darktable =
        Darktable::from_environment()?.with_scratch_root(output.work_dir("darktable")?);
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

    let mut samples: BTreeMap<String, Sample> = BTreeMap::new();
    let mut lost = Vec::new();
    for (sha, edit) in &memory.edits {
        let Some(past) = own_part(edit)? else {
            continue;
        };
        match analyze(&edit.raw, sha, &darktable, &output) {
            Ok(analysis) if analysis.measurements.is_some() => {
                samples.insert(
                    sha.clone(),
                    Sample {
                        edit: past,
                        analysis,
                    },
                );
            }
            Ok(_) => told.push(format!("{}: darktable cannot open it", edit.raw.display())),
            // Measured by an older dtpilot, and away now.
            Err(_) if !edit.raw.is_file() => lost.push(sha.clone()),
            Err(error) => return Err(error),
        }
    }
    for sha in &lost {
        memory.edits.remove(sha);
    }

    // What the taste in use was learned from.
    let old_taste: Option<Taste> = match std::fs::read(&taste_path) {
        Ok(bytes) => Some(
            serde_json::from_slice(&bytes)
                .with_context(|| format!("cannot understand {}", taste_path.display()))?,
        ),
        Err(_) => None,
    };
    let old_sha = if old_taste.is_some() {
        sha256_file(&taste_path)?
    } else {
        String::new()
    };
    let adopted: Edits = match &old_taste {
        Some(_) if memory.taste_sha256 == old_sha => memory.adopted.clone(),
        // From `dtpilot taste`: it names the sidecars it was learned from.
        Some(taste) => memory
            .edits
            .iter()
            .filter(|(_, e)| {
                e.dtpilot.is_none() && taste.records.iter().any(|r| r.sidecar == e.name)
            })
            .map(|(s, e)| (s.clone(), e.clone()))
            .collect(),
        None => Edits::new(),
    };
    let same_lesson = |sha: &String| {
        adopted.get(sha).is_some_and(|old| {
            let new = &memory.edits[sha];
            old.sidecar == new.sidecar && old.dtpilot == new.dtpilot
        })
    };
    let (old_shas, new_shas): (Vec<String>, Vec<String>) =
        samples.keys().cloned().partition(same_lesson);

    let all: Vec<Sample> = samples.values().cloned().collect();
    let taste = Taste::learn(&all);
    let mut learned = Relearned {
        generated: iso_utc(SystemTime::now()),
        folders: options.from.to_vec(),
        photos: samples.len(),
        away,
        new: new_shas
            .iter()
            .map(|sha| {
                let edit = &memory.edits[sha];
                let what = match &edit.dtpilot {
                    Some(dtpilot) => changes(dtpilot, &edit.sidecar)?
                        .iter()
                        .map(|c| c.describe())
                        .collect(),
                    None => vec!["your own edit".to_owned()],
                };
                Ok((edit.name.clone(), what))
            })
            .collect::<Result<_>>()?,
        not_used: told,
        checked: vec![],
        adopted: false,
        verdict: String::new(),
    };

    if samples.len() < FEWEST {
        learned.verdict = format!(
            "found {} graded photos, and needs at least {FEWEST}: nothing changed",
            samples.len()
        );
    } else if old_taste.is_none() {
        learned.adopted = true;
        learned.verdict = format!("learned your style from {} photos", samples.len());
    } else if new_shas.is_empty() && samples.len() >= adopted.len() {
        learned.verdict = "nothing new since the last time: your style stays as it is".into();
    } else {
        let library = StyleLibrary::load(options.styles)?;
        let mut old_samples: BTreeMap<String, Sample> = BTreeMap::new();
        for (sha, edit) in &adopted {
            if let (Some(sample), Some(past)) = (samples.get(sha), own_part(edit)?) {
                old_samples.insert(
                    sha.clone(),
                    Sample {
                        edit: past,
                        analysis: sample.analysis.clone(),
                    },
                );
            }
        }
        // Learned without the photo, so that neither taste is praised for remembering it. A taste
        // whose photos are not here is used as it is.
        let old_without = |sha: &String| {
            if old_samples.len() < FEWEST {
                return old_taste.clone().expect("checked above");
            }
            Taste::learn(&without(&old_samples, sha))
        };
        for sha in to_check(&new_shas, &old_shas) {
            let edit = &memory.edits[&sha];
            if !edit.raw.is_file() {
                continue;
            }
            let renders = Renders {
                darktable: &darktable,
                output: &output,
                edit,
                sample: &samples[&sha],
                library: &library,
            };
            let tastes = [old_without(&sha), Taste::learn(&without(&samples, &sha))];
            let checked = match renders.check(&tastes) {
                Err(_) if !edit.raw.is_file() => continue, // moved away just now
                checked => checked?,
            };
            if let Some((old, new)) = checked {
                learned.checked.push(Checked {
                    photo: edit.name.clone(),
                    new_edit: new_shas.contains(&sha),
                    old,
                    new,
                });
            }
        }
        let (old, new) = learned.means();
        learned.adopted = !learned.checked.is_empty() && new < old - CLOSER;
        let read = format!("read {} edits, {} new", samples.len(), new_shas.len());
        learned.verdict = if learned.checked.is_empty() {
            format!("{read}: no photo could be checked, so your style stays as it is")
        } else if learned.adopted {
            format!(
                "{read}: your new style is closer to them ({new:.2} instead of {old:.2}) and is now in use"
            )
        } else {
            format!(
                "{read}: your earlier style is still closer to them ({old:.2}, the new one {new:.2}), so the old one stays. The new edits count again next time"
            )
        };
    }

    // Checked before the style changes: a run that stops here leaves it as it was.
    match open_config {
        Some(open) => {
            open.verify()?;
            snapshot.verify_photos_unchanged()?;
        }
        None => snapshot.verify()?,
    }
    let mut moved = 0;
    for (raw, was) in &before {
        match stamp(raw) {
            Ok(now) => ensure!(now == *was, "{} changed during the run", raw.display()),
            Err(_) if options.beside_darktable && !raw.exists() => moved += 1,
            Err(error) => return Err(error),
        }
    }
    if moved > 0 {
        writeln!(
            report,
            "{moved} photos were moved or removed during the run; they are looked for again next time"
        )?;
    }

    if learned.adopted {
        let bytes = serde_json::to_string_pretty(&taste)?.into_bytes();
        let path = output.write(TASTE_FILE, &bytes)?;
        memory.adopted = memory
            .edits
            .iter()
            .filter(|(sha, _)| samples.contains_key(*sha))
            .map(|(s, e)| (s.clone(), e.clone()))
            .collect();
        memory.taste_sha256 = sha256_file(&path)?;
    }
    output.write_work(MEMORY, &serde_json::to_vec(&memory)?)?;
    let page = output.write(RELEARN_REPORT, render_relearned(&learned).as_bytes())?;
    output.remove_work(WORK)?;
    output.remove_work("darktable")?;
    if options.beside_darktable {
        output.remove_work(FROZEN_CONFIG)?;
    }
    for (name, what) in &learned.new {
        writeln!(report, "new: {name}: {}", what.join("; "))?;
    }
    for line in &learned.not_used {
        writeln!(report, "not used: {line}")?;
    }
    if away > 0 {
        writeln!(
            report,
            "{away} photos were not found now; what was learned from them stays"
        )?;
    }
    if learned.adopted {
        report.push_str(&summary(&taste));
    }
    writeln!(report, "report: {}", page.display())?;
    writeln!(report, "result: {}", learned.verdict)?;
    Ok(report)
}

fn without(samples: &BTreeMap<String, Sample>, sha: &str) -> Vec<Sample> {
    samples
        .iter()
        .filter(|(s, _)| *s != sha)
        .map(|(_, s)| s.clone())
        .collect()
}

/// One photo of the check.
struct Renders<'a> {
    darktable: &'a Darktable,
    output: &'a Output,
    edit: &'a Remembered,
    sample: &'a Sample,
    library: &'a StyleLibrary,
}

impl Renders<'_> {
    /// How far dtpilot's edit with each taste is from the owner's; `None` when their framing
    /// cannot be lined up.
    fn check(&self, tastes: &[Taste; 2]) -> Result<Option<(f64, f64)>> {
        // An earlier, stopped run may have left files; darktable does not overwrite.
        self.output.remove_work(WORK)?;
        let import = self.output.work_dir(Path::new(WORK).join("import"))?;
        let template = self.darktable.import_sidecar(&self.edit.raw, &import)?;
        let mut texts = Vec::new();
        for taste in tastes {
            let mut decision = decide(&self.sample.analysis, Some(taste), self.library);
            texts.push(plan_sidecar(&template, &mut decision, self.library, Some(taste))?.0);
        }
        let owner = self.render(&disable_modules(&self.edit.sidecar, &GEOMETRY)?.0, "yours")?;
        let distance = |image: &LinearImage| -> Result<Option<f64>> {
            if (image.width, image.height) != (owner.width, owner.height) {
                return Ok(None);
            }
            Ok(Some(compare(image, &owner)?.mean_delta_e as f64))
        };
        let Some(old) = distance(&self.render(&texts[0], "old")?)? else {
            return Ok(None);
        };
        if texts[0] == texts[1] {
            return Ok(Some((old, old)));
        }
        Ok(distance(&self.render(&texts[1], "new")?)?.map(|new| (old, new)))
    }

    fn render(&self, text: &str, which: &str) -> Result<LinearImage> {
        let folder = Path::new(WORK).join(which);
        let xmp = self
            .output
            .write_work(folder.join("edit.xmp"), text.as_bytes())?;
        let jpg = self.output.work_dir(&folder)?.join("render.jpg");
        let mut request = RenderRequest::new(&self.edit.raw, &jpg);
        request.xmp = Some(xmp);
        request.max_edge = Some(EDGE);
        self.darktable.render(&request)?;
        LinearImage::load_srgb(&jpg)
    }
}

/// `--undo`: the taste from before the last change is used again (doing it twice goes back).
pub fn undo(out: &Path) -> Result<String> {
    let output = Output::open(out, &[])?;
    let mut backups: Vec<PathBuf> = std::fs::read_dir(output.root())?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(BACKUP_PREFIX))
        .map(|e| e.path().join(TASTE_FILE))
        .filter(|p| p.is_file())
        .collect();
    backups.sort();
    let Some(last) = backups.pop() else {
        bail!("there is no earlier style to go back to");
    };
    let bytes = std::fs::read(&last)?;
    serde_json::from_slice::<Taste>(&bytes)
        .with_context(|| format!("cannot understand {}", last.display()))?;
    output.write(TASTE_FILE, &bytes)?;
    Ok(format!(
        "result: your earlier style is in use again (from {})\n",
        last.parent().unwrap_or(&last).display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_takes_new_edits_first_and_the_others_evenly() {
        let names = |p: &str, n: usize| (0..n).map(|i| format!("{p}{i:02}")).collect::<Vec<_>>();
        let picked = to_check(&names("new", 20), &names("old", 31));
        assert_eq!(picked.iter().filter(|p| p.starts_with("new")).count(), 6);
        assert_eq!(picked.len(), 12);
        assert_eq!(picked.last().unwrap(), "old30");
        assert_eq!(to_check(&names("new", 2), &names("old", 3)).len(), 5);
        assert_eq!(to_check(&[], &names("old", 100)).len(), 12);
        assert_eq!(to_check(&names("new", 1), &[]).len(), 1);
    }

    #[test]
    fn undo_goes_back_and_forth_between_two_styles() {
        let dir = tempfile::tempdir().unwrap();
        let output = Output::open(dir.path(), &[]).unwrap();
        assert!(undo(dir.path()).is_err());
        let taste = |photos: usize| {
            let mut t = Taste::learn(&[]);
            t.photos = photos;
            serde_json::to_vec(&t).unwrap()
        };
        let now = || std::fs::read(dir.path().join(TASTE_FILE)).unwrap();
        output.write(TASTE_FILE, &taste(1)).unwrap();
        output.write(TASTE_FILE, &taste(2)).unwrap();
        for expected in [1, 2] {
            // Backup folders are named by the second.
            std::thread::sleep(std::time::Duration::from_millis(1100));
            undo(dir.path()).unwrap();
            assert_eq!(now(), taste(expected));
        }
    }
}
