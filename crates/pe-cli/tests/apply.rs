//! `dtpilot apply`: a dry run by default, sidecars placed next to the RAWs with --confirm, the
//! owner's own sidecars kept unless --replace-existing (then backed up first), RAWs never changed,
//! and a RAW changed since autopilot refused.

use std::path::Path;
use std::process::Command;

use pe_testkit::reference_file;

fn dtpilot(args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_dtpilot"))
        .args(args)
        .output()
        .unwrap();
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
    )
}

/// Every file under a folder with its bytes and modification time.
fn fingerprints(dir: &Path) -> Vec<(String, Vec<u8>, std::time::SystemTime)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let m = std::fs::metadata(&p).unwrap();
                out.push((
                    p.display().to_string(),
                    std::fs::read(&p).unwrap(),
                    m.modified().unwrap(),
                ));
            }
        }
    }
    out.sort();
    out
}

fn raw_state(path: &Path) -> (Vec<u8>, std::time::SystemTime) {
    (
        std::fs::read(path).unwrap(),
        std::fs::metadata(path).unwrap().modified().unwrap(),
    )
}

#[test]
fn apply_places_sidecars_only_when_confirmed_and_keeps_the_owners_own() {
    let Some(raw) = reference_file("test-raws/photo-69.ARW") else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let input = pe_core::places::resolve(scratch.path()).unwrap().join("in");
    std::fs::create_dir_all(input.join("trip")).unwrap();
    let fresh = input.join("trip/Fuji.ARW");
    let edited = input.join("Fuji2.ARW");
    std::fs::copy(&raw, &fresh).unwrap();
    std::fs::copy(&raw, &edited).unwrap();
    let owners = input.join("Fuji2.ARW.xmp");
    std::fs::write(&owners, "the owner's edit").unwrap();
    let styles = scratch.path().join("styles");
    std::fs::create_dir(&styles).unwrap();
    let out = scratch.path().join("out");
    let o = out.to_str().unwrap();
    let (ok, text) = dtpilot(&[
        "autopilot",
        input.to_str().unwrap(),
        "--out",
        o,
        "--styles",
        styles.to_str().unwrap(),
    ]);
    assert!(ok, "{text}");
    assert!(text.contains("dtpilot apply --out"), "{text}");
    let placed = input.join("trip/Fuji.ARW.xmp");
    let ours = std::fs::read(out.join("trip/Fuji.ARW.xmp")).unwrap();
    let raws_before = [raw_state(&fresh), raw_state(&edited)];

    // Dry run: nothing written anywhere, not even the log.
    let (inputs_before, out_before) = (fingerprints(&input), fingerprints(&out));
    let (ok, text) = dtpilot(&["apply", "--out", o]);
    assert!(ok, "{text}");
    assert!(
        text.contains(&format!("would place {}", placed.display())),
        "{text}"
    );
    assert!(text.contains("the photo has its own sidecar"), "{text}");
    assert!(text.contains("dry run: nothing was written"), "{text}");
    assert_eq!(fingerprints(&input), inputs_before);
    assert_eq!(fingerprints(&out), out_before);

    // Confirmed: the fresh photo gets dtpilot's sidecar, the owner's edit is kept.
    let (ok, text) = dtpilot(&["apply", "--out", o, "--confirm"]);
    assert!(ok, "{text}");
    assert!(text.contains("1 sidecars placed"), "{text}");
    assert_eq!(std::fs::read(&placed).unwrap(), ours);
    assert_eq!(
        std::fs::read_to_string(&owners).unwrap(),
        "the owner's edit"
    );
    let log = std::fs::read_to_string(out.join("dtpilot-log.jsonl")).unwrap();
    assert!(
        log.contains(&format!(
            "\"action\":\"place\",\"path\":\"{}\"",
            placed.display()
        )),
        "{log}"
    );
    // Again: nothing to do.
    let (ok, text) = dtpilot(&["apply", "--out", o, "--confirm"]);
    assert!(ok, "{text}");
    assert!(text.contains("already dtpilot's"), "{text}");
    assert!(text.contains("0 sidecars placed"), "{text}");

    // Asked to replace: the owner's sidecar is backed up into the output folder first.
    let (ok, text) = dtpilot(&["apply", "--out", o, "--confirm", "--replace-existing"]);
    assert!(ok, "{text}");
    assert!(text.contains("replaced"), "{text}");
    assert_eq!(
        std::fs::read(&owners).unwrap(),
        std::fs::read(out.join("Fuji2.ARW.xmp")).unwrap()
    );
    let backup = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("backup-")
        })
        .unwrap()
        .join("replaced-next-to-photos/Fuji2.ARW.xmp");
    assert_eq!(std::fs::read_to_string(backup).unwrap(), "the owner's edit");

    // The RAWs were only read.
    assert_eq!([raw_state(&fresh), raw_state(&edited)], raws_before);

    // A RAW that changed since autopilot ran is refused.
    std::fs::remove_file(&placed).unwrap();
    std::fs::write(&fresh, b"another photo").unwrap();
    let (ok, text) = dtpilot(&["apply", "--out", o, "--confirm"]);
    assert!(ok, "{text}");
    assert!(
        text.contains("refused    trip/Fuji.ARW: the RAW changed"),
        "{text}"
    );
    assert!(!placed.exists());
}
