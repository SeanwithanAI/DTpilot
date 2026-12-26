//! Analysing a real RAW with darktable: measured, cached, unsupported files skipped, nothing written
//! outside the output folder.

use pe_analyze::{Support, analyze};
use pe_darktable::runner::Darktable;
use pe_output::{InputSnapshot, Output};
use pe_testkit::reference_file;

#[test]
fn a_raw_is_measured_once_and_then_read_from_the_cache() {
    let (Some(raw), Some(dng)) = (
        reference_file("test-raws/photo-20.ARW"),
        reference_file("test-raws/photo-17.DNG"),
    ) else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let output = Output::open(
        &folder.path().join("out"),
        &[raw.parent().unwrap().to_path_buf()],
    )
    .unwrap();
    let darktable = Darktable::from_environment()
        .unwrap()
        .with_scratch_root(output.work_dir("darktable").unwrap());
    let inputs = InputSnapshot::take(&[raw.clone(), dng.clone()]).unwrap();
    let sha = inputs.sha256(&raw).unwrap().to_owned();

    let first = analyze(&raw, &sha, &darktable, &output).unwrap();
    assert_eq!(first.support, Support::Supported);
    let m = first.measurements.as_ref().unwrap();
    // darktable may round the long edge down by a pixel.
    assert!((767..=768).contains(&m.width.max(m.height)), "{m:?}");
    assert!(m.sky_share > 0.3, "{m:?}");
    assert_eq!(first.exif.camera(), "SONY ILCE-6000");

    // Second time: the same result from the cache, without darktable (an unusable runner).
    let broken = Darktable::new("/nonexistent/darktable-cli", folder.path()).unwrap();
    assert_eq!(analyze(&raw, &sha, &broken, &output).unwrap(), first);

    // ProRAW is recognised and not rendered.
    let dng_sha = inputs.sha256(&dng).unwrap().to_owned();
    let skipped = analyze(&dng, &dng_sha, &broken, &output).unwrap();
    assert!(matches!(skipped.support, Support::Unsupported(_)));
    assert!(skipped.measurements.is_none());

    inputs.verify().unwrap();
    // Only the cache stays behind in the work area; the render and scratch config are gone.
    let work = output.root().join(".work");
    let mut left: Vec<String> = Vec::new();
    for entry in walk(&work) {
        left.push(
            entry
                .strip_prefix(&work)
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        );
    }
    left.sort();
    let mut expected = [
        format!("analysis/{dng_sha}.json"),
        format!("analysis/{sha}.json"),
    ];
    expected.sort();
    assert_eq!(left, expected);
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}
