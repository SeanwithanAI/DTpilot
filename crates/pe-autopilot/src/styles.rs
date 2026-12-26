//! The styles dtpilot may apply: `.dtstyle` files in the folders given, found by the style's own
//! name (darktable replaces `|` with `_` in file names, so names are read from inside the files).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use pe_darktable::Style;

#[derive(Debug, Default)]
pub struct StyleLibrary {
    styles: Vec<(PathBuf, Style)>,
    /// Files that could not be read, with the reason (shown in the report, never fatal).
    pub unreadable: Vec<(PathBuf, String)>,
}

impl StyleLibrary {
    /// Reads every `.dtstyle` file directly inside each folder. A missing folder is an error; an
    /// unreadable file is listed in [`StyleLibrary::unreadable`].
    pub fn load(folders: &[PathBuf]) -> Result<Self> {
        let mut library = Self::default();
        for folder in folders {
            let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
                .with_context(|| format!("cannot list styles in {}", folder.display()))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("dtstyle"))
                })
                .collect();
            files.sort();
            for file in files {
                match Style::load(&file) {
                    Ok(style) => library.styles.push((file, style)),
                    Err(error) => library.unreadable.push((file, format!("{error:#}"))),
                }
            }
        }
        Ok(library)
    }

    /// The first style with this exact name, in folder order.
    pub fn find(&self, name: &str) -> Option<(&Path, &Style)> {
        self.styles
            .iter()
            .find(|(_, s)| s.name == name)
            .map(|(p, s)| (p.as_path(), s))
    }

    /// Every style read, in folder and file order.
    pub fn styles(&self) -> impl Iterator<Item = &Style> {
        self.styles.iter().map(|(_, s)| s)
    }

    pub fn len(&self) -> usize {
        self.styles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.styles.is_empty()
    }
}
