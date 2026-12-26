//! `dtpilot relearn`'s page: what was learned, from which photos, and whether it is closer to the
//! owner's edits than what was in use.

use std::fmt::Write as _;
use std::path::PathBuf;

use crate::html::esc;
use crate::learn::STYLE;

pub const RELEARN_REPORT: &str = "learned.html";

/// One photo of the check: mean CIEDE2000 to the owner's edit, with that photo left out of both.
#[derive(Clone, Debug, PartialEq)]
pub struct Checked {
    pub photo: String,
    pub new_edit: bool,
    pub old: f64,
    pub new: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Relearned {
    pub generated: String,
    pub folders: Vec<PathBuf>,
    /// Photos the taste is learned from.
    pub photos: usize,
    /// Of those, how many could not be found this time.
    pub away: usize,
    /// New or changed since the taste in use: the sidecar, and what the owner changed.
    pub new: Vec<(String, Vec<String>)>,
    pub not_used: Vec<String>,
    pub checked: Vec<Checked>,
    pub adopted: bool,
    pub verdict: String,
}

impl Relearned {
    /// The check's means: the taste in use, the new one.
    pub fn means(&self) -> (f64, f64) {
        let n = self.checked.len().max(1) as f64;
        (
            self.checked.iter().map(|c| c.old).sum::<f64>() / n,
            self.checked.iter().map(|c| c.new).sum::<f64>() / n,
        )
    }
}

pub fn render_relearned(l: &Relearned) -> String {
    let mut h = String::new();
    h.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    h.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    let _ = write!(
        h,
        "<title>What dtpilot learned</title>\n<style>{STYLE}</style>\n</head>\n<body>\n<main>\n\
         <h1>What dtpilot learned</h1>\n<p class=\"muted\">{}</p>\n<p><strong>{}</strong></p>\n",
        esc(&l.generated),
        esc(&l.verdict)
    );
    let folders: Vec<String> = l
        .folders
        .iter()
        .map(|f| esc(&f.display().to_string()))
        .collect();
    let _ = writeln!(
        h,
        "<p>{} photos you graded, from {}. {}</p>",
        l.photos,
        folders.join(", "),
        if l.away > 0 {
            format!(
                "{} of them were not found this time and still count.",
                l.away
            )
        } else {
            String::new()
        }
    );
    if !l.new.is_empty() {
        h.push_str(
            "<h2>New or changed</h2>\n<table>\n<tr><th>Photo</th><th>What you did</th></tr>\n",
        );
        for (photo, what) in &l.new {
            let what: Vec<String> = what.iter().map(|w| esc(w)).collect();
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td>{}</td></tr>",
                esc(photo),
                what.join("<br>")
            );
        }
        h.push_str("</table>\n");
    }
    if !l.checked.is_empty() {
        let (old, new) = l.means();
        h.push_str(
            "<h2>The check</h2>\n<p>How far dtpilot's edit is from yours (lower is closer). Each photo \
             was left out of both styles before its check.</p>\n<table>\n<tr><th>Photo</th>\
             <th>Style in use before</th><th>New style</th></tr>\n",
        );
        for c in &l.checked {
            let _ = writeln!(
                h,
                "<tr><td>{}{}</td><td>{:.2}</td><td>{:.2}</td></tr>",
                esc(&c.photo),
                if c.new_edit { " (new)" } else { "" },
                c.old,
                c.new
            );
        }
        let _ = writeln!(
            h,
            "<tr><th>Mean</th><th>{old:.2}</th><th>{new:.2}</th></tr>\n</table>"
        );
    }
    if !l.not_used.is_empty() {
        h.push_str("<h2>Not used</h2>\n<ul>\n");
        for line in &l.not_used {
            let _ = writeln!(h, "<li>{}</li>", esc(line));
        }
        h.push_str("</ul>\n");
    }
    h.push_str("</main>\n</body>\n</html>\n");
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_says_what_was_learned_and_checked() {
        let l = Relearned {
            generated: "2026-12-23T00:00:00Z".into(),
            folders: vec!["/photos".into(), "/nas".into()],
            photos: 32,
            away: 3,
            new: vec![("a<b>.xmp".into(), vec!["exposure: exposure 1 → 0.7".into()])],
            not_used: vec!["c.xmp: made with a look".into()],
            checked: vec![
                Checked {
                    photo: "a".into(),
                    new_edit: true,
                    old: 8.0,
                    new: 6.0,
                },
                Checked {
                    photo: "b".into(),
                    new_edit: false,
                    old: 6.0,
                    new: 7.0,
                },
            ],
            adopted: true,
            verdict: "closer".into(),
        };
        assert_eq!(l.means(), (7.0, 6.5));
        let h = render_relearned(&l);
        for part in [
            "32 photos you graded, from /photos, /nas. 3 of them were not found",
            "<td>a&lt;b&gt;.xmp</td><td>exposure: exposure 1 → 0.7</td>",
            "<td>a (new)</td><td>8.00</td><td>6.00</td>",
            "<th>Mean</th><th>7.00</th><th>6.50</th>",
            "<li>c.xmp: made with a look</li>",
        ] {
            assert!(h.contains(part), "{part} not in {h}");
        }
    }
}
