//! Helpers for tests that use the images under `reference/`.
//!
//! Those images are not in git, so a test must cope with them being absent. The rule: a missing
//! file is a loud skip by default, and a hard failure when `PE_REQUIRE_REFERENCE=1` is set.
//! the author's full checks sets that variable after verifying `reference/MANIFEST.sha256`, so a green CI
//! run always used the real images.

use std::path::PathBuf;

/// Environment variable that turns a missing reference file into a test failure.
pub const REQUIRE_ENV: &str = "PE_REQUIRE_REFERENCE";

/// Absolute path of the repository's `reference/` directory.
pub fn reference_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference")
}

/// Path of a file under `reference/`, or `None` after printing a skip notice if it is missing.
///
/// # Panics
/// Panics if the file is missing and `PE_REQUIRE_REFERENCE=1`.
pub fn reference_file(relative: &str) -> Option<PathBuf> {
    let path = reference_root().join(relative);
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
    fn reference_root_points_at_the_repository_folder() {
        // The public copy of the program has no reference folder.
        assert!(reference_root().ends_with("../../reference"));
        assert!(reference_root().join("../Cargo.toml").is_file() || !reference_root().exists());
    }
}
