//! Helpers for tests that use the author's photos, edits and styles under `reference/`.
//!
//! That folder is private and not in git, so a test must cope with its absence. The rule: what is missing
//! is a loud skip by default, and a hard failure when `PE_REQUIRE_REFERENCE=1` is set.
//! `cargo xtask ci` sets that variable when the folder is there, after verifying
//! `reference/MANIFEST.sha256`, so a green run on the author's computer always used the real files.
//!
//! Tests call the photos `photo-01` and so on; `reference/photo-names.txt` has their real names.

use std::path::PathBuf;

/// Environment variable that turns a missing reference file into a test failure.
pub const REQUIRE_ENV: &str = "PE_REQUIRE_REFERENCE";

/// Absolute path of the repository's `reference/` directory.
pub fn reference_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference")
}

fn with_real_names(text: &str, names: &str) -> String {
    names
        .lines()
        .filter_map(|line| line.split_once('='))
        .fold(text.to_owned(), |text, (alias, name)| {
            text.replace(alias, name)
        })
}

/// This text with the real names of the photos in place of `photo-01` and so on.
pub fn real_names(text: &str) -> String {
    let names = std::fs::read_to_string(reference_root().join("photo-names.txt"));
    with_real_names(text, &names.unwrap_or_default())
}

/// Path of a file under `reference/`, whether it is there or not.
pub fn reference_path(relative: &str) -> PathBuf {
    reference_root().join(real_names(relative))
}

/// Whether the `reference/` folder is there; prints a skip notice if not.
///
/// # Panics
/// Panics if it is missing and `PE_REQUIRE_REFERENCE=1`.
pub fn reference_present() -> bool {
    reference_file("MANIFEST.sha256").is_some()
}

/// Path of a file under `reference/`, or `None` after printing a skip notice if it is missing.
///
/// # Panics
/// Panics if the file is missing and `PE_REQUIRE_REFERENCE=1`.
pub fn reference_file(relative: &str) -> Option<PathBuf> {
    let path = reference_path(relative);
    if path.is_file() {
        return Some(path);
    }
    if std::env::var(REQUIRE_ENV).is_ok_and(|v| v == "1") {
        panic!("reference file missing: reference/{relative}");
    }
    eprintln!("SKIPPED: reference file missing: reference/{relative}");
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photos_are_found_by_their_real_names() {
        let names = "photo-01=A street\nphoto-02=A tree\n";
        assert_eq!(
            with_real_names("raws/photo-02.ARW", names),
            "raws/A tree.ARW"
        );
        assert_eq!(
            with_real_names("raws/photo-02.ARW", ""),
            "raws/photo-02.ARW"
        );
    }
}
