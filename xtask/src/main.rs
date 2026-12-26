//! Project task runner: `cargo xtask <command>`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use pe_darktable::runner::{Darktable, RenderRequest, sha256_file};
use pe_metrics::{LinearImage, compare};

#[derive(Parser)]
#[command(about = "Project tasks")]
struct Cli {
    #[command(subcommand)]
    command: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Verify reference images, then run format check, lints and all tests.
    Ci,
    /// Refuse photos, edits, styles and private words in git; run before every push.
    CheckPublic,
    /// Check every file in reference/MANIFEST.sha256 is present and unchanged.
    VerifyReference,
    /// Render one reference RAW through the guarded darktable runner and compare it with the
    /// stored baseline render. Proves the real darktable config stays untouched.
    DtRender {
        /// Required: confirms this is the self-check render.
        #[arg(long)]
        check: bool,
    },
    /// Render every Sony test RAW with darktable as scene-linear Rec.2020 and store the result at
    /// 1/8 size in reference/darktable-linear/. Existing files are kept.
    UpdateDarktableLinear,
    /// Read every darktable sidecar (.xmp) under a folder and check, in memory only, that dtpilot writes
    /// each back byte for byte and that every parameter blob encodes back identically. Writes nothing.
    CheckSidecars {
        /// Folder to search recursively, e.g. ~/Pictures/Photography.
        dir: PathBuf,
    },
    /// For every Sony test RAW: let darktable write its import sidecar for a copy, then render the RAW
    /// with that sidecar and without any, and check the two renders are pixel-identical.
    CheckTemplate {
        /// Only RAWs whose name contains this text.
        #[arg(long)]
        only: Option<String>,
    },
    /// Render a style from the darktable library onto the style test RAWs, as the renders in
    /// reference/style-renders were made (long edge 2048, JPEG 95, with the owner's presets),
    /// through the guarded runner. Existing renders are kept.
    UpdateStyleRenders {
        /// The style's name in the darktable library.
        #[arg(long)]
        style: String,
        /// File name suffix: renders are written as `<raw>_<suffix>.jpg`.
        #[arg(long)]
        suffix: String,
    },
}

/// The five test RAWs that styles are rendered onto.
const STYLE_RAWS: [&str; 5] = ["photo-03", "photo-11", "photo-20", "photo-24", "photo-29"];

fn main() -> Result<()> {
    match Cli::parse().command {
        Task::Ci => ci(),
        Task::CheckPublic => check_public(),
        Task::VerifyReference => verify_reference(),
        Task::DtRender { check } => {
            ensure!(check, "only `dt-render --check` is implemented");
            dt_render_check()
        }
        Task::UpdateDarktableLinear => update_darktable_linear(),
        Task::UpdateStyleRenders { style, suffix } => update_style_renders(&style, &suffix),
        Task::CheckSidecars { dir } => check_sidecars(&dir),
        Task::CheckTemplate { only } => check_template(only.as_deref()),
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the repo")
        .to_path_buf()
}

fn run(step: &str, command: &mut Command) -> Result<()> {
    println!("== {step}");
    let status = command
        .current_dir(repo_root())
        .status()
        .with_context(|| format!("{step}: cannot start"))?;
    ensure!(status.success(), "{step} failed");
    Ok(())
}

fn ci() -> Result<()> {
    println!("== nothing private in git");
    check_public()?;
    let photos = pe_testkit::reference_root().is_dir();
    if photos {
        println!("== verify reference images");
        verify_reference()?;
    } else {
        println!("== the author's photos are not here: tests that need them skip themselves");
    }
    run(
        "format check",
        Command::new("cargo").args(["fmt", "--all", "--check"]),
    )?;
    run(
        "lints",
        Command::new("cargo").args([
            "clippy",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ]),
    )?;
    run(
        "build the tests",
        Command::new("cargo").args(["test", "--workspace", "--no-run"]),
    )?;
    run_tests(photos)?;
    println!("== all checks passed");
    Ok(())
}

/// How many parts of the tests run at once. darktable-cli uses several cores and about 2 GB itself.
const TEST_LANES: usize = 3;

/// Runs every test, in parts that do not depend on each other: one per test file, the longest
/// first, and one each for the unit tests, the doc tests and the AI clients (against local
/// stand-in servers only). A part's output is printed when it is done.
fn run_tests(photos: bool) -> Result<()> {
    let mut names = std::collections::BTreeSet::new();
    for krate in fs::read_dir(repo_root().join("crates"))? {
        let Ok(files) = fs::read_dir(krate?.path().join("tests")) else {
            continue;
        };
        for file in files {
            let path = file?.path();
            if path.extension().is_some_and(|e| e == "rs") {
                names.extend(path.file_stem().map(|n| n.to_string_lossy().into_owned()));
            }
        }
    }
    let longest = [
        "autopilot",
        "evaluate",
        "mimic",
        "suggest",
        "relearn",
        "learn",
    ];
    let mut names: Vec<String> = names.into_iter().collect();
    names.sort_by_key(|n| longest.iter().position(|l| l == n).unwrap_or(longest.len()));
    let words = |part: &[&str]| part.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    let mut parts: Vec<Vec<String>> = names
        .iter()
        .map(|n| words(&["--workspace", "--test", n]))
        .collect();
    parts.push(words(&["--workspace", "--lib", "--bins"]));
    parts.push(words(&["--workspace", "--doc"]));
    parts.push(words(&["-p", "pe-ai", "--features", "http"]));

    let count = parts.len();
    let waiting = std::sync::Mutex::new(parts.into_iter());
    let failed = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..TEST_LANES {
            scope.spawn(|| {
                loop {
                    let Some(part) = waiting.lock().unwrap().next() else {
                        break;
                    };
                    let result = Command::new("cargo")
                        .arg("test")
                        .args(&part)
                        .env(pe_testkit::REQUIRE_ENV, if photos { "1" } else { "0" })
                        .current_dir(repo_root())
                        .output();
                    let part = part.join(" ");
                    let ok = result.as_ref().is_ok_and(|o| o.status.success());
                    if !ok {
                        failed.lock().unwrap().push(part.clone());
                    }
                    let text = match result {
                        Ok(o) => [o.stderr, o.stdout].concat(),
                        Err(error) => format!("cannot start: {error}").into_bytes(),
                    };
                    println!("== tests: {part}\n{}", String::from_utf8_lossy(&text));
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    ensure!(failed.is_empty(), "tests failed: {}", failed.join("; "));
    println!("== {count} parts of the tests passed");
    Ok(())
}

/// Refuses what must not become public: this repository is, from the moment of a push. Every file git
/// tracks, its name, and the commits not pushed yet are searched for the author's private words
/// (`reference/private-words.txt`, one a line).
fn check_public() -> Result<()> {
    const PHOTOS: [&str; 12] = [
        "arw", "dng", "raf", "cr2", "cr3", "nef", "jpg", "jpeg", "tif", "tiff", "xmp", "dtstyle",
    ];
    let root = repo_root();
    let git = |words: &[&str]| -> Result<String> {
        let output = Command::new("git")
            .current_dir(&root)
            .args(words)
            .output()?;
        ensure!(output.status.success(), "git {words:?} failed");
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let list = root.join("reference").join("private-words.txt");
    let words = match fs::read_to_string(&list) {
        Ok(text) => text.to_lowercase(),
        Err(_) if !root.join("reference").exists() => String::new(),
        Err(e) => bail!("cannot read {}: {e}", list.display()),
    };
    let words: Vec<&str> = words
        .lines()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect();
    // "Mt.Name", "mt_name" and "Mt Name" are the same name.
    let same = |text: &str| text.to_lowercase().replace(['.', '_', ' '], "-");
    let words: Vec<String> = words.iter().map(|w| same(w)).collect();
    let mut found = Vec::new();
    let mut search = |place: String, text: &str| {
        let text = same(text);
        // The word itself is not printed: this output may end up in a public log.
        for (i, _) in words
            .iter()
            .enumerate()
            .filter(|(_, w)| text.contains(w.as_str()))
        {
            found.push(format!("{place}: private word {}", i + 1));
        }
    };
    let files = git(&["ls-files", "-z"])?;
    let mut photos = Vec::new();
    for name in files.split('\0').filter(|n| !n.is_empty()) {
        search(name.to_owned(), name);
        let path = Path::new(name);
        if path
            .extension()
            .is_some_and(|e| PHOTOS.contains(&e.to_string_lossy().to_lowercase().as_str()))
        {
            photos.push(format!("{name}: a photo, edit or style"));
        }
        let bytes = fs::read(root.join(path)).unwrap_or_default();
        search(name.to_owned(), &String::from_utf8_lossy(&bytes));
    }
    // Commits with their messages, addresses and what they add; without a remote yet, all of them.
    let new = ["--branches", "--not", "--remotes"];
    let about = git(&[&["log", "--format=%an %ae %cn %ce%n%B"][..], &new].concat())?;
    let changes = git(&[&["log", "-p", "--format="][..], &new].concat())?;
    let added: Vec<&str> = changes.lines().filter(|l| l.starts_with('+')).collect();
    search("a commit not pushed yet".into(), &about);
    search("a commit not pushed yet".into(), &added.join("\n"));
    found.extend(photos);
    ensure!(
        found.is_empty(),
        "this must not become public:\n  {}",
        found.join("\n  ")
    );
    println!(
        "public: no photo, edit, style or private word in git ({} words)",
        words.len()
    );
    Ok(())
}

fn verify_reference() -> Result<()> {
    let reference = repo_root().join("reference");
    let manifest = fs::read_to_string(reference.join("MANIFEST.sha256"))
        .context("cannot read reference/MANIFEST.sha256")?;
    let mut problems = Vec::new();
    let mut checked = 0;
    for line in manifest.lines().filter(|l| !l.trim().is_empty()) {
        // `sha256sum` format: 64 hex digits, two spaces, path.
        let (expected, relative) = line
            .split_once("  ")
            .with_context(|| format!("malformed manifest line: {line}"))?;
        let path = reference.join(relative);
        if !path.is_file() {
            problems.push(format!("missing: {relative}"));
        } else if sha256_file(&path)? != expected {
            problems.push(format!("changed: {relative}"));
        }
        checked += 1;
    }
    ensure!(checked > 0, "reference/MANIFEST.sha256 is empty");
    if !problems.is_empty() {
        bail!(
            "reference images do not match the manifest:\n  {}",
            problems.join("\n  ")
        );
    }
    println!("reference: {checked} files present and unchanged");
    Ok(())
}

fn dt_render_check() -> Result<()> {
    let name = pe_testkit::real_names("photo-20");
    let reference = repo_root().join("reference");
    let scratch = tempfile_dir()?;
    let output = scratch.join(format!("{name}_check.jpg"));

    let mut request = RenderRequest::new(
        reference.join(format!("test-raws/{name}.ARW")),
        output.clone(),
    );
    request.max_edge = Some(2048);
    let report = Darktable::from_environment()?.render(&request)?;
    println!(
        "darktable render done; {} files in the real config checked before and after: unchanged",
        report.config_files_checked
    );

    let fresh = LinearImage::load_srgb(&output)?;
    let stored =
        LinearImage::load_srgb(&reference.join(format!("style-renders/{name}_baseline.jpg")))?;
    let result = compare(&fresh, &stored)?;
    println!(
        "fresh render vs stored baseline ({}x{}): mean ΔE2000 {:.4}, p95 {:.4}, max {:.4}, SSIM {:.5}",
        fresh.width,
        fresh.height,
        result.mean_delta_e,
        result.p95_delta_e,
        result.max_delta_e,
        result.ssim
    );
    fs::remove_dir_all(&scratch).ok();
    ensure!(
        result.mean_delta_e < 0.5,
        "fresh darktable render differs from the stored baseline (mean ΔE2000 {:.3})",
        result.mean_delta_e
    );
    Ok(())
}

/// A fresh directory under the system temp dir for this process.
fn tempfile_dir() -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("pe-xtask-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Renders `raw` with darktable as scene-linear Rec.2020 floating point: no tone mapping, no user
/// presets, as-shot white balance, darktable's standard color matrix.
fn darktable_linear(raw: &Path, output: &Path) -> Result<()> {
    let mut request = RenderRequest::new(raw, output);
    request.icc_type = Some("LIN_REC2020".into());
    request.apply_custom_presets = false;
    request.extra_conf = vec![
        ("plugins/darkroom/workflow".into(), "none".into()),
        ("plugins/imageio/format/tiff/bpp".into(), "32".into()),
        ("plugins/imageio/format/tiff/compress".into(), "0".into()),
    ];
    Darktable::from_environment()?.render(&request)?;
    Ok(())
}

fn update_darktable_linear() -> Result<()> {
    let reference = repo_root().join("reference");
    let target = reference.join("darktable-linear");
    fs::create_dir_all(&target)?;
    let scratch = tempfile_dir()?;
    let mut raws: Vec<PathBuf> = fs::read_dir(reference.join("test-raws"))?
        .map(|e| e.map(|e| e.path()))
        .collect::<std::io::Result<_>>()?;
    raws.retain(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("arw")));
    raws.sort();
    for raw in &raws {
        let stem = raw.file_stem().unwrap().to_string_lossy();
        let stored = target.join(format!("{stem}.tif"));
        if stored.exists() {
            println!("kept    {stem}");
            continue;
        }
        let full = scratch.join(format!("{stem}.tif"));
        darktable_linear(raw, &full)?;
        let small = LinearImage::load_linear_rec2020(&full)?.downscale(8);
        fs::remove_file(&full).ok();
        small.save_tiff(&stored)?;
        println!("written {stem} ({}x{})", small.width, small.height);
    }
    fs::remove_dir_all(&scratch).ok();
    println!("Now refresh reference/MANIFEST.sha256 (see reference/README.md).");
    Ok(())
}

fn update_style_renders(style: &str, suffix: &str) -> Result<()> {
    ensure!(
        !suffix.is_empty()
            && suffix
                .chars()
                .all(|c| c.is_alphanumeric() || "-_.".contains(c)),
        "the suffix may only contain letters, digits, '-', '_' and '.'"
    );
    let reference = repo_root().join("reference");
    let target = reference.join("style-renders");
    let darktable = Darktable::from_environment()?;
    let scratch = tempfile_dir()?;
    for raw in STYLE_RAWS.map(pe_testkit::real_names) {
        let stored = target.join(format!("{raw}_{suffix}.jpg"));
        if stored.exists() {
            println!("kept    {}", stored.display());
            continue;
        }
        let source = reference.join("test-raws").join(format!("{raw}.ARW"));
        let render = |style: Option<&str>, name: &str| -> Result<PathBuf> {
            let output = scratch.join(name);
            let mut request = RenderRequest::new(&source, &output);
            request.max_edge = Some(2048);
            request.style = style.map(str::to_owned);
            let report = darktable.render(&request)?;
            println!(
                "  darktable: {} config files checked unchanged",
                report.config_files_checked
            );
            Ok(output)
        };
        let styled = render(Some(style), &format!("{raw}-styled.jpg"))?;
        // darktable renders without a style it cannot find; refuse that.
        let plain = render(None, &format!("{raw}-plain.jpg"))?;
        let (a, b) = (
            LinearImage::load_srgb(&styled)?,
            LinearImage::load_srgb(&plain)?,
        );
        let difference = compare(&a, &b)?.mean_delta_e;
        ensure!(
            difference > 0.5,
            "the style \"{style}\" changed nothing (mean ΔE {difference:.2}); is it in the darktable library?"
        );
        fs::copy(&styled, &stored)?;
        println!(
            "written {} (ΔE {difference:.1} from no style)",
            stored.display()
        );
    }
    fs::remove_dir_all(&scratch).ok();
    println!("Now refresh reference/MANIFEST.sha256 (see reference/README.md).");
    Ok(())
}

fn check_sidecars(dir: &Path) -> Result<()> {
    use pe_darktable::xmpdoc::Document;
    use pe_darktable::{Sidecar, decode_blob, encode_blob, layouts};

    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in
            fs::read_dir(&current).with_context(|| format!("cannot read {}", current.display()))?
        {
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("xmp"))
            {
                files.push(path);
            }
        }
    }
    files.sort();
    let (mut problems, mut blobs, mut entries) = (Vec::new(), 0, 0);
    for path in &files {
        let original = fs::read_to_string(path)?;
        let document = match Document::parse(&original) {
            Ok(d) => d,
            Err(e) => {
                problems.push(format!("{}: {e:#}", path.display()));
                continue;
            }
        };
        if document.to_xml() != original {
            problems.push(format!(
                "{}: not written back byte for byte",
                path.display()
            ));
        }
        for (_, array) in &document.arrays {
            for item in &array.items {
                if let pe_darktable::xmpdoc::Item::Struct(fields) = item {
                    for (key, value) in fields {
                        if key == "darktable:params" || key == "darktable:blendop_params" {
                            if encode_blob(&decode_blob(value)?) != *value {
                                problems
                                    .push(format!("{}: a {key} string differs", path.display()));
                            }
                            blobs += 1;
                        }
                    }
                }
            }
        }
        match Sidecar::parse(&original) {
            Ok(sidecar) => {
                if Some(&pe_darktable::write::history_array(&sidecar.history))
                    != document.array("darktable:history")
                {
                    problems.push(format!("{}: history not rebuilt exactly", path.display()));
                }
                if let Some(stored) = document.property("darktable:history_current_hash") {
                    let version = document
                        .property("darktable:iop_order_version")
                        .unwrap_or("0")
                        .parse()?;
                    let computed = pe_darktable::write::history_hash(
                        &sidecar.history,
                        sidecar.history_end,
                        version,
                        document.property("darktable:iop_order_list"),
                    );
                    if computed.as_deref() != Some(stored) {
                        problems.push(format!("{}: history hash differs", path.display()));
                    }
                }
                for item in &sidecar.history {
                    let fields = match item.decode() {
                        Ok(f) => f,
                        Err(e) => {
                            problems.push(format!("{}: {e:#}", path.display()));
                            continue;
                        }
                    };
                    let fresh = layouts().encode_params(&item.operation, item.version, &fields)?;
                    if fresh != item.params {
                        problems.push(format!(
                            "{}: {} does not encode back",
                            path.display(),
                            item.label()
                        ));
                    }
                    entries += 1;
                }
            }
            Err(e) => problems.push(format!("{}: {e:#}", path.display())),
        }
    }
    println!(
        "{} sidecars, {entries} history entries, {blobs} parameter strings checked under {}",
        files.len(),
        dir.display()
    );
    if !problems.is_empty() {
        bail!("{} problems:\n  {}", problems.len(), problems.join("\n  "));
    }
    println!("all written back byte for byte");
    Ok(())
}

fn check_template(only: Option<&str>) -> Result<()> {
    let reference = repo_root().join("reference");
    let darktable = Darktable::from_environment()?;
    let scratch = tempfile_dir()?;
    let mut raws: Vec<PathBuf> = fs::read_dir(reference.join("test-raws"))?
        .map(|e| e.map(|e| e.path()))
        .collect::<std::io::Result<_>>()?;
    raws.retain(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("arw")));
    raws.retain(|p| only.is_none_or(|o| p.to_string_lossy().contains(o)));
    raws.sort();
    let mut failures = Vec::new();
    for raw in &raws {
        let stem = raw.file_stem().unwrap().to_string_lossy().into_owned();
        let text = darktable.import_sidecar(raw, &scratch.join("work"))?;
        let xmp_dir = scratch.join("xmp");
        fs::create_dir_all(&xmp_dir)?;
        let xmp = xmp_dir.join(format!("{stem}.ARW.xmp"));
        fs::write(&xmp, &text)?;
        let plain = scratch.join(format!("{stem}-plain.png"));
        let with_xmp = scratch.join(format!("{stem}-xmp.png"));
        let mut request = RenderRequest::new(raw, &plain);
        request.max_edge = Some(1024);
        darktable.render(&request)?;
        let mut request = RenderRequest::new(raw, &with_xmp);
        request.max_edge = Some(1024);
        request.xmp = Some(xmp.clone());
        darktable.render(&request)?;
        // Same decoded 8-bit values give the same floats, so this is exact pixel equality; the PNG
        // files themselves differ in the metadata darktable embeds.
        let (ia, ib) = (
            LinearImage::load_srgb(&plain)?,
            LinearImage::load_srgb(&with_xmp)?,
        );
        let identical = (ia.width, ia.height) == (ib.width, ib.height) && ia.pixels == ib.pixels;
        println!(
            "{stem}: {} entries, {}x{}, pixels {}",
            pe_darktable::Sidecar::parse(&text)?.history.len(),
            ia.width,
            ia.height,
            if identical { "identical" } else { "DIFFER" }
        );
        if !identical {
            failures.push(stem);
        }
        for file in [&plain, &with_xmp, &xmp] {
            fs::remove_file(file).ok();
        }
    }
    fs::remove_dir_all(&scratch).ok();
    ensure!(
        failures.is_empty(),
        "renders with darktable's import sidecar differ from renders without one: {failures:?}"
    );
    println!(
        "{} RAWs: the import sidecar renders pixel for pixel like no sidecar",
        raws.len()
    );
    Ok(())
}
