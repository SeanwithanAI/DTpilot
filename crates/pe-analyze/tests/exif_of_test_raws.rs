//! EXIF of the test RAWs, against the values in reference/README.md.

use pe_analyze::Exif;
use pe_testkit::reference_file;

fn close(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() <= b.abs() * 0.01 + 1e-9)
}

#[test]
fn sony_a6000_and_a6700_exif_is_read() {
    let Some(fuji) = reference_file("test-raws/photo-69.ARW") else {
        return;
    };
    let exif = Exif::read(&fuji).unwrap();
    assert_eq!(exif.camera(), "SONY ILCE-6000", "{exif:?}");
    assert!(close(exif.exposure_time, 1.0 / 800.0), "{exif:?}");
    assert!(close(exif.f_number, 8.0), "{exif:?}");
    assert!(
        exif.date_time.as_deref().unwrap().starts_with("2026:01:04"),
        "{exif:?}"
    );
    assert!(exif.ev100().unwrap() > 13.0, "{exif:?}");

    let Some(lobby) = reference_file("test-raws/photo-43.ARW") else {
        return;
    };
    let exif = Exif::read(&lobby).unwrap();
    assert_eq!(exif.camera(), "SONY ILCE-6700", "{exif:?}");
    assert!(close(exif.iso, 1600.0), "{exif:?}");
    assert!(close(exif.exposure_time, 1.0 / 100.0), "{exif:?}");
    assert!(close(exif.f_number, 5.0), "{exif:?}");
    assert!(
        exif.focal_length.is_some() && exif.lens.is_some(),
        "{exif:?}"
    );
    assert!(exif.ev100().unwrap() < 8.0, "{exif:?}");
}

#[test]
fn iphone_proraw_exif_is_read_too() {
    let Some(dng) = reference_file("test-raws/photo-73.DNG") else {
        return;
    };
    let exif = Exif::read(&dng).unwrap();
    assert_eq!(exif.make.as_deref(), Some("Apple"), "{exif:?}");
    assert!(close(exif.iso, 80.0), "{exif:?}");
}

/// `DTPILOT_EXIF_DIR` names another folder of RAWs to compare.
#[test]
fn every_raw_reads_as_exiv2_reads_it() {
    let folder = match std::env::var_os("DTPILOT_EXIF_DIR") {
        Some(dir) => dir.into(),
        None => match reference_file("test-raws/photo-69.ARW") {
            Some(raw) => raw.parent().unwrap().to_path_buf(),
            None => return,
        },
    };
    let (mut pending, mut compared) = (vec![folder], 0);
    while let Some(dir) = pending.pop() {
        for path in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|e| ["ARW", "DNG"].iter().any(|raw| e.eq_ignore_ascii_case(raw)))
            {
                let exiv2 = Exif::read_with_exiv2(&path).unwrap();
                assert_eq!(Exif::read(&path).unwrap(), exiv2, "{}", path.display());
                compared += 1;
            }
        }
    }
    assert!(compared > 0);
    println!("{compared} RAWs read alike");
}
