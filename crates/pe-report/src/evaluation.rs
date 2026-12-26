//! The leave-one-out evaluation (`dtpilot evaluate`): for each of the owner's past edits, dtpilot's
//! sidecar (from a taste learned without that photo) and two baselines, each rendered by darktable
//! and compared with the owner's own render by CIEDE2000. Written as `evaluation.json` and a
//! self-contained `evaluation.html`.

use std::fmt::Write as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::html::{esc, url_path};

/// File names in the output folder.
pub const EVALUATION_FILE: &str = "evaluation.json";
pub const EVALUATION_REPORT: &str = "evaluation.html";

/// One candidate's render and its distance to the owner's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    /// Mean CIEDE2000 to the owner's render.
    pub mean_delta_e: f64,
    /// The render, relative to the output folder.
    pub preview: PathBuf,
}

/// One past edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhotoResult {
    /// The owner's sidecar, relative to the evaluated folder.
    pub sidecar: PathBuf,
    /// The owner's render (geometry modules off), relative to the output folder.
    pub owner_preview: Option<PathBuf>,
    /// The owner's style, if any, and dtpilot's.
    pub owner_style: Option<String>,
    pub dtpilot_style: Option<String>,
    /// Exposure (applied, EV): the owner's and dtpilot's, with dtpilot's reasons.
    #[serde(default)]
    pub owner_exposure: Option<f64>,
    #[serde(default)]
    pub dtpilot_exposure: Option<f64>,
    #[serde(default)]
    pub dtpilot_reasons: Vec<String>,
    /// Geometry modules turned off in the owner's render so the renders line up.
    pub geometry_off: Vec<String>,
    pub dtpilot: Option<Candidate>,
    /// darktable's import sidecar with the exposure dtpilot decided, no style, nothing else.
    pub no_style: Option<Candidate>,
    /// The same with the owner's most-used style.
    pub most_used_style: Option<Candidate>,
    /// Why the photo was not compared.
    pub skipped: Option<String>,
    /// With `--try-styles`: of the shortlisted styles on top of dtpilot's edit, the one closest to
    /// the owner's render (chosen knowing the owner's edit: a ceiling, not a rule).
    #[serde(default)]
    pub best_style: Option<StyleTry>,
    /// With `--try-styles`: every shortlisted style tried on this photo, in shortlist order.
    #[serde(default)]
    pub style_tries: Vec<StyleTry>,
}

/// One style tried on top of dtpilot's edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StyleTry {
    pub style: String,
    pub mean_delta_e: f64,
}

/// The whole evaluation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Evaluation {
    pub folder: PathBuf,
    pub generated: String,
    /// The owner's most-used style (the second baseline), and whether its file was found.
    pub most_used_style: Option<String>,
    pub photos: Vec<PhotoResult>,
    /// With `--try-styles`: the shortlisted styles and their mean change of ΔE2000 against
    /// dtpilot alone on the screening photos (negative: closer), best first.
    #[serde(default)]
    pub shortlist: Vec<StyleTry>,
}

/// Mean distances over the photos where all of dtpilot and the given baselines were rendered.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub compared: usize,
    pub dtpilot: f64,
    pub no_style: f64,
    /// `None` without the most-used style's file.
    pub most_used_style: Option<f64>,
    /// Photos where dtpilot is closer than both baselines (than no style, without the second).
    pub dtpilot_closest: usize,
}

impl Evaluation {
    pub fn summary(&self) -> Summary {
        let with_style = self.most_used_style.is_some()
            && self.photos.iter().any(|p| p.most_used_style.is_some());
        let rows: Vec<(f64, f64, Option<f64>)> = self
            .photos
            .iter()
            .filter_map(|p| {
                let d = p.dtpilot.as_ref()?.mean_delta_e;
                let n = p.no_style.as_ref()?.mean_delta_e;
                let s = p.most_used_style.as_ref().map(|c| c.mean_delta_e);
                if with_style && s.is_none() {
                    return None;
                }
                Some((d, n, s))
            })
            .collect();
        let count = rows.len().max(1) as f64;
        Summary {
            compared: rows.len(),
            dtpilot: rows.iter().map(|r| r.0).sum::<f64>() / count,
            no_style: rows.iter().map(|r| r.1).sum::<f64>() / count,
            most_used_style: with_style
                .then(|| rows.iter().filter_map(|r| r.2).sum::<f64>() / count),
            dtpilot_closest: rows
                .iter()
                .filter(|(d, n, s)| d < n && s.is_none_or(|s| *d < s))
                .count(),
        }
    }

    /// With `--try-styles`: over the photos that have both, (photos, dtpilot's mean ΔE2000, the
    /// mean when each photo keeps the closer of dtpilot alone and its best shortlisted style).
    pub fn best_of_styles(&self) -> Option<(usize, f64, f64)> {
        let rows: Vec<(f64, f64)> = self
            .photos
            .iter()
            .filter_map(|p| {
                let d = p.dtpilot.as_ref()?.mean_delta_e;
                Some((d, p.best_style.as_ref()?.mean_delta_e.min(d)))
            })
            .collect();
        if rows.is_empty() {
            return None;
        }
        let n = rows.len() as f64;
        Some((
            rows.len(),
            rows.iter().map(|r| r.0).sum::<f64>() / n,
            rows.iter().map(|r| r.1).sum::<f64>() / n,
        ))
    }

    /// Phase 2's done criterion: on average dtpilot is closer to the owner's edits than both
    /// baselines (decided 2026-12-13).
    /// Without the most-used style's render (its file not found) the criterion is not met.
    pub fn passed(&self) -> bool {
        let s = self.summary();
        let style_ok = match (&self.most_used_style, s.most_used_style) {
            (None, _) => true,
            (Some(_), Some(m)) => s.dtpilot < m,
            (Some(_), None) => false,
        };
        s.compared > 0 && s.dtpilot < s.no_style && style_ok
    }
}

/// The evaluation page.
pub fn render_evaluation(e: &Evaluation) -> String {
    let s = e.summary();
    let style_name = e.most_used_style.as_deref().unwrap_or("(none)");
    let mut h = String::new();
    h.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    h.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    h.push_str("<title>dtpilot evaluation</title>\n<style>");
    h.push_str(STYLE);
    h.push_str("</style>\n</head>\n<body>\n<main>\n<h1>dtpilot evaluation</h1>\n");
    let _ = writeln!(
        h,
        "<p class=\"muted\">{} · {}</p>",
        esc(&e.folder.display().to_string()),
        esc(&e.generated)
    );
    let _ = writeln!(
        h,
        "<section class=\"box {}\">\n<h3>{}</h3>\n<p>Mean CIEDE2000 to your own edits over {} photos \
         (lower is closer): <strong>dtpilot {:.2}</strong>, no style {:.2}, {}.</p>\n\
         <p>dtpilot is the closest of the three on {} of {} photos.</p>",
        if e.passed() { "pass" } else { "fail" },
        if e.passed() {
            "Passed: dtpilot is closer to your edits than both baselines"
        } else {
            "Not passed: dtpilot is not closer than every baseline"
        },
        s.compared,
        s.dtpilot,
        s.no_style,
        match s.most_used_style {
            Some(m) => format!("always {} {m:.2}", esc(style_name)),
            None => format!(
                "always {} not rendered (its file was not found)",
                esc(style_name)
            ),
        },
        s.dtpilot_closest,
        s.compared
    );
    h.push_str(
        "<p class=\"muted\">Each photo: taste learned from your other edits; dtpilot edits the RAW; \
         the baselines are darktable's import sidecar with the same exposure, with no style and with \
         your most-used style. Your own render has its geometry modules (crop, perspective, lens) \
         turned off so the renders line up; dtpilot does not touch geometry.</p>\n</section>\n",
    );
    h.push_str(
        "<table>\n<tr><th>Photo</th><th>Yours</th><th>dtpilot</th><th>ΔE dtpilot</th>\
         <th>ΔE no style</th><th>ΔE style</th><th>Exposure (yours / dtpilot)</th>\
         <th>Styles (yours / dtpilot)</th></tr>\n",
    );
    for p in &e.photos {
        let img = |path: &Option<PathBuf>| {
            path.as_ref().map_or(String::new(), |p| {
                let url = url_path(p);
                format!("<a href=\"{url}\"><img src=\"{url}\" loading=\"lazy\" alt=\"\"></a>")
            })
        };
        let de = |c: &Option<Candidate>| {
            c.as_ref()
                .map_or("–".to_owned(), |c| format!("{:.2}", c.mean_delta_e))
        };
        let ev = |e: Option<f64>| e.map_or("–".to_owned(), |e| format!("{e:+.2}"));
        let best = match (&p.dtpilot, &p.no_style) {
            (Some(d), Some(n)) => {
                d.mean_delta_e < n.mean_delta_e
                    && p.most_used_style
                        .as_ref()
                        .is_none_or(|s| d.mean_delta_e < s.mean_delta_e)
            }
            _ => false,
        };
        let _ = writeln!(
            h,
            "<tr><td>{}{}</td><td>{}</td><td>{}</td><td class=\"n{}\">{}</td><td class=\"n\">{}</td>\
             <td class=\"n\">{}</td><td class=\"n\" title=\"{}\">{} / {}</td><td>{} / {}</td></tr>",
            esc(&p.sidecar.display().to_string()),
            p.skipped.as_ref().map_or(String::new(), |w| format!(
                "<br><span class=\"muted\">skipped: {}</span>",
                esc(w)
            )),
            img(&p.owner_preview),
            img(&p.dtpilot.as_ref().map(|c| c.preview.clone())),
            if best { " best" } else { "" },
            de(&p.dtpilot),
            de(&p.no_style),
            de(&p.most_used_style),
            esc(&p.dtpilot_reasons.join("; ")),
            ev(p.owner_exposure),
            ev(p.dtpilot_exposure),
            esc(p.owner_style.as_deref().unwrap_or("none")),
            esc(p.dtpilot_style.as_deref().unwrap_or("none")),
        );
    }
    h.push_str("</table>\n</main>\n</body>\n</html>\n");
    h
}

const STYLE: &str = "
:root { color-scheme: dark; }
body { margin: 0; padding: 1.5rem; background: #262626; color: #ddd; font: 15px/1.5 system-ui, sans-serif; }
main { max-width: 1500px; margin: 0 auto; }
a { color: #8ab4e0; }
.muted { color: #9a9a9a; }
.box { background: #303030; border: 1px solid #444; border-radius: 6px; padding: 1rem 1.2rem; margin: 1rem 0; }
.box.pass { border-left: 4px solid #7fb07f; } .box.fail { border-left: 4px solid #e0a050; }
table { border-collapse: collapse; width: 100%; }
th, td { padding: .3rem .5rem; border-bottom: 1px solid #3a3a3a; text-align: left; vertical-align: top; }
td.n { text-align: right; font-variant-numeric: tabular-nums; }
td.best { color: #7fb07f; font-weight: 600; }
img { width: 220px; height: auto; display: block; }
";

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(d: f64) -> Option<Candidate> {
        Some(Candidate {
            mean_delta_e: d,
            preview: "evaluation/x.jpg".into(),
        })
    }

    fn photo(name: &str, d: f64, n: f64, s: Option<f64>) -> PhotoResult {
        PhotoResult {
            sidecar: name.into(),
            owner_preview: Some("evaluation/o.jpg".into()),
            owner_style: None,
            dtpilot_style: None,
            owner_exposure: None,
            dtpilot_exposure: None,
            dtpilot_reasons: vec![],
            geometry_off: vec![],
            dtpilot: candidate(d),
            no_style: candidate(n),
            most_used_style: s.and_then(candidate),
            skipped: None,
            best_style: None,
            style_tries: vec![],
        }
    }

    #[test]
    fn the_summary_and_the_criterion() {
        let mut e = Evaluation {
            folder: "/p".into(),
            generated: "2026-12-13T00:00:00Z".into(),
            most_used_style: Some("Cloudy outdoor warmify".into()),
            photos: vec![
                photo("a.ARW.xmp", 4.0, 5.0, Some(6.0)),
                photo("b.ARW.xmp", 6.0, 5.0, Some(7.0)),
                PhotoResult {
                    skipped: Some("framing differs".into()),
                    dtpilot: None,
                    ..photo("c.ARW.xmp", 0.0, 0.0, None)
                },
            ],
            shortlist: vec![],
        };
        assert_eq!(e.best_of_styles(), None);
        e.photos[0].best_style = Some(StyleTry {
            style: "X".into(),
            mean_delta_e: 3.0,
        });
        e.photos[1].best_style = Some(StyleTry {
            style: "Y".into(),
            mean_delta_e: 7.0,
        });
        // A style only counts where it is closer: (4 → 3) and (6 stays 6).
        assert_eq!(e.best_of_styles(), Some((2, 5.0, 4.5)));
        e.photos[0].best_style = None;
        e.photos[1].best_style = None;
        let s = e.summary();
        assert_eq!(s.compared, 2);
        assert_eq!(
            (s.dtpilot, s.no_style, s.most_used_style),
            (5.0, 5.0, Some(6.5))
        );
        assert_eq!(s.dtpilot_closest, 1);
        // A tie with a baseline does not pass.
        assert!(!e.passed());
        e.photos[1].dtpilot = candidate(5.5);
        assert!(e.passed());
        // Without the most-used style's renders the criterion is not met.
        let mut missing = e.clone();
        for p in &mut missing.photos {
            p.most_used_style = None;
        }
        assert!(!missing.passed());
        let h = render_evaluation(&e);
        assert!(h.contains("Passed"));
        assert!(h.contains(
            "<strong>dtpilot 4.75</strong>, no style 5.00, always Cloudy outdoor warmify 6.50"
        ));
        assert!(h.contains("skipped: framing differs"));
        assert!(!h.contains("http"));
    }
}
