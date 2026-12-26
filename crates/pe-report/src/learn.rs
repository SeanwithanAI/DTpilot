//! `dtpilot learn`'s page: per photo of an autopilot run, whether the owner changed it after
//! dtpilot, and what.

use std::fmt::Write as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::html::esc;

pub const LEARN_FILE: &str = "learn.json";
pub const LEARN_REPORT: &str = "learn.html";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhotoChanges {
    /// The RAW, relative to the run's photo folder.
    pub raw: PathBuf,
    pub status: String,
    /// What the owner changed, one line per module instance.
    pub changes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Learned {
    pub run: PathBuf,
    pub taste_from: PathBuf,
    pub generated: String,
    /// The owner's own edits in `taste_from` the taste was learned from.
    pub from_folder: usize,
    /// Photos of the run the owner changed, learned from as their edits.
    pub from_run: usize,
    pub photos: Vec<PhotoChanges>,
}

pub fn render_learn(l: &Learned) -> String {
    let mut h = String::new();
    h.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    h.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    h.push_str("<title>dtpilot learn</title>\n<style>");
    h.push_str(STYLE);
    h.push_str("</style>\n</head>\n<body>\n<main>\n<h1>What you changed after dtpilot</h1>\n");
    let _ = writeln!(
        h,
        "<p class=\"muted\">Run {} · {}</p>\n<p>The new taste is learned from {} of your own edits in {} \
         and the {} photos below you changed. Photos you left as dtpilot wrote them are not learned \
         from.</p>",
        esc(&l.run.display().to_string()),
        esc(&l.generated),
        l.from_folder,
        esc(&l.taste_from.display().to_string()),
        l.from_run
    );
    h.push_str("<table>\n<tr><th>Photo</th><th>Status</th><th>What you changed</th></tr>\n");
    for p in &l.photos {
        let changes: Vec<String> = p.changes.iter().map(|c| esc(c)).collect();
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(&p.raw.display().to_string()),
            esc(&p.status),
            changes.join("<br>")
        );
    }
    h.push_str("</table>\n</main>\n</body>\n</html>\n");
    h
}

pub(crate) const STYLE: &str = "
:root { color-scheme: dark; }
body { margin: 0; padding: 1.5rem; background: #262626; color: #ddd; font: 15px/1.5 system-ui, sans-serif; }
main { max-width: 1200px; margin: 0 auto; }
.muted { color: #9a9a9a; }
table { border-collapse: collapse; width: 100%; }
th, td { padding: .3rem .5rem; border-bottom: 1px solid #3a3a3a; text-align: left; vertical-align: top; }
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_photo_and_its_changes() {
        let l = Learned {
            run: "/runs/a".into(),
            taste_from: "/photos".into(),
            generated: "2026-12-13T00:00:00Z".into(),
            from_folder: 31,
            from_run: 1,
            photos: vec![
                PhotoChanges {
                    raw: "a.ARW".into(),
                    status: "changed: learned from".into(),
                    changes: vec!["exposure: exposure 1.1 → 0.7".into()],
                },
                PhotoChanges {
                    raw: "b<c>.ARW".into(),
                    status: "unchanged: not learned from".into(),
                    changes: vec![],
                },
            ],
        };
        let h = render_learn(&l);
        assert!(h.contains("from 31 of your own edits in /photos and the 1 photos"));
        assert!(h.contains(
            "<td>a.ARW</td><td>changed: learned from</td><td>exposure: exposure 1.1 → 0.7</td>"
        ));
        assert!(h.contains("b&lt;c&gt;.ARW"));
        assert!(!h.contains("http"));
    }
}
