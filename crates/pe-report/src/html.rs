//! The report page: one HTML file with inline CSS and no scripts, fonts or other external assets.
//! Previews are linked relatively (they sit in `previews/` next to it), so the output folder can be
//! moved or copied as a whole.

use std::fmt::Write as _;
use std::path::Path;

use pe_autopilot::{Outcome, PickedBy, style_check};
use pe_taste::Taste;

/// File name of the report in the output folder.
pub const REPORT_FILE: &str = "report.html";

/// What the report is built from.
pub struct ReportInput<'a> {
    /// The input folder, as shown in the header.
    pub folder: &'a Path,
    /// When the run happened (ISO 8601, UTC).
    pub generated: String,
    /// `None` when the run had no `--taste`.
    pub taste: Option<&'a Taste>,
    /// Every photo of the run, skipped ones included.
    pub outcomes: &'a [Outcome],
}

/// The handoff note: what the owner does with the sidecars.
const HANDOFF: &str = "Put each sidecar next to its RAW (same folder, same name plus <code>.xmp</code>) \
     with <code>dtpilot apply --out FOLDER --confirm</code> (without <code>--confirm</code> it only shows \
     what it would do; an existing sidecar is kept unless <code>--replace-existing</code> is given, \
     and then backed up first), <strong>before</strong> importing the photo into darktable: darktable reads sidecars only on \
     import, and its library wins afterwards. For a photo already in the library, use \
     <em>history stack → load sidecar file</em> in darktable instead. A RAW that already has a \
     sidecar is flagged below.";

const STYLE: &str = "
:root { color-scheme: dark; --bg: #262626; --card: #303030; --line: #444; --text: #ddd;
  --muted: #9a9a9a; --ok: #7fb07f; --look: #e0a050; --skip: #b07070; }
* { box-sizing: border-box; }
body { margin: 0; padding: 1.5rem; background: var(--bg); color: var(--text);
  font: 15px/1.5 system-ui, sans-serif; }
main { max-width: 1500px; margin: 0 auto; }
h1 { margin: 0 0 .25rem; font-size: 1.6rem; }
h2 { margin: 0 0 .5rem; font-size: 1.15rem; word-break: break-all; }
h3 { margin: 1.2rem 0 .4rem; font-size: 1rem; }
a { color: #8ab4e0; }
code { font-size: .9em; }
.muted { color: var(--muted); }
.box { background: var(--card); border: 1px solid var(--line); border-radius: 6px;
  padding: 1rem 1.2rem; margin: 1rem 0; }
.handoff { border-left: 4px solid var(--look); }
.counts span { margin-right: 1.5rem; }
.badge { display: inline-block; padding: 0 .5rem; border-radius: 4px; font-size: .8rem;
  font-weight: 600; color: #1a1a1a; vertical-align: middle; margin-left: .5rem; }
.badge.ok { background: var(--ok); } .badge.look { background: var(--look); }
.badge.skip { background: var(--skip); }
.pair { display: grid; grid-template-columns: repeat(auto-fit, minmax(380px, 1fr)); gap: .75rem; }
figure { margin: 0; }
figure img { width: 100%; height: auto; display: block; background: #1c1c1c; }
figcaption { color: var(--muted); font-size: .85rem; padding-top: .2rem; }
dl { display: grid; grid-template-columns: max-content 1fr; gap: .3rem 1rem; margin: .8rem 0 0; }
dt { color: var(--muted); }
dd { margin: 0; }
ul { margin: .2rem 0; padding-left: 1.2rem; }
table { border-collapse: collapse; }
td { padding: .1rem 1rem .1rem 0; }
td.n { text-align: right; }
";

/// The whole page.
pub fn render_html(input: &ReportInput) -> String {
    let outcomes = input.outcomes;
    let written = outcomes.iter().filter(|o| !o.skipped()).count();
    let by_hand: Vec<(usize, &Outcome)> = outcomes
        .iter()
        .enumerate()
        .filter(|(_, o)| o.decision.edit_by_hand())
        .collect();
    let skipped: Vec<&Outcome> = outcomes.iter().filter(|o| o.skipped()).collect();

    let mut h = String::new();
    h.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    h.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    let _ = writeln!(
        h,
        "<title>dtpilot report: {}</title>",
        esc(&input.folder.display().to_string())
    );
    let _ = writeln!(h, "<style>{STYLE}</style>\n</head>\n<body>\n<main>");

    // Header.
    let _ = writeln!(
        h,
        "<header>\n<h1>dtpilot report</h1>\n<p class=\"muted\">{} · {}</p>",
        esc(&input.folder.display().to_string()),
        esc(&input.generated)
    );
    let _ = writeln!(
        h,
        "<p class=\"counts\"><span>{} photos</span><span>{written} sidecars written</span>\
         <span>{} to look at by hand</span><span>{} skipped</span></p>\n</header>",
        outcomes.len(),
        by_hand.len(),
        skipped.len()
    );
    let _ = writeln!(
        h,
        "<section class=\"box handoff\">\n<h3>Next step</h3>\n<p>{HANDOFF}</p>\n</section>"
    );
    taste_section(&mut h, input.taste);

    // Lists.
    h.push_str("<section class=\"box\">\n<h3>Look at by hand</h3>\n");
    if by_hand.is_empty() {
        h.push_str("<p class=\"muted\">None.</p>\n");
    } else {
        h.push_str("<ul>\n");
        for (i, o) in &by_hand {
            let _ = writeln!(
                h,
                "<li><a href=\"#photo-{i}\">{}</a>: confidence {:.0} %{}</li>",
                esc(&o.raw.display().to_string()),
                o.decision.confidence * 100.0,
                if o.decision.flags.is_empty() {
                    String::new()
                } else {
                    format!("; {}", esc(&o.decision.flags.join("; ")))
                }
            );
        }
        h.push_str("</ul>\n");
    }
    h.push_str("<h3>Skipped</h3>\n");
    if skipped.is_empty() {
        h.push_str("<p class=\"muted\">None.</p>\n");
    } else {
        h.push_str("<ul>\n");
        for o in &skipped {
            let _ = writeln!(
                h,
                "<li>{}: {}</li>",
                esc(&o.raw.display().to_string()),
                esc(&o.decision.flags.join("; "))
            );
        }
        h.push_str("</ul>\n");
    }
    h.push_str("</section>\n");

    for (i, o) in outcomes.iter().enumerate() {
        if !o.skipped() {
            photo_section(&mut h, i, o);
        }
    }
    h.push_str("</main>\n</body>\n</html>\n");
    h
}

fn taste_section(h: &mut String, taste: Option<&Taste>) {
    h.push_str("<section class=\"box\">\n<h3>Taste</h3>\n");
    let Some(taste) = taste else {
        h.push_str(
            "<p>No taste given (<code>--taste</code>): darktable's default exposure (+0.7 EV) with \
             generic guards, and no styles.</p>\n</section>\n",
        );
        return;
    };
    let _ = writeln!(
        h,
        "<p>Learned from {} past sidecars, {} of them edited beyond darktable's import.</p>\n<ul>",
        taste.photos, taste.edited
    );
    match &taste.exposure {
        Some(e) => {
            let _ = writeln!(
                h,
                "<li>Exposure: {:+.2} EV {:+.2} × key, from {} photos, typical error {:.2} EV. \
                 Your edits ended at a key of {:+.1} / {:+.1} / {:+.1} EV (10th / 50th / 90th \
                 percentile); the brightest 5 % went up to {:+.1} EV over middle grey.</li>",
                e.intercept,
                e.slope,
                e.samples,
                e.residual_ev,
                e.result_key_ev[0],
                e.result_key_ev[1],
                e.result_key_ev[2],
                e.highlight_ev
            );
        }
        None => h.push_str(
            "<li>Exposure: too few edited photos to learn from; darktable's default used.</li>\n",
        ),
    }
    let wb = &taste.white_balance;
    let _ = writeln!(
        h,
        "<li>White balance: darktable's kept on {} of {}; median change {:+.1} mired (spread \
         {:.1}): {}.</li>\n</ul>",
        wb.kept,
        wb.samples,
        wb.median_shift_mired,
        wb.spread_mired,
        if wb.consistent() {
            "consistent, but only reported for now (darktable's detection is still used)"
        } else {
            "not consistent, darktable's detection used"
        }
    );
    if let Some(agx) = &taste.agx {
        let end = |name: &str, e: &pe_taste::AgxEnd| match agx.usual(e) {
            Some(v) => format!(
                "{name} {v:+.2} EV (changed on {} of {}, leave-one-out error {:.2} EV)",
                e.changed, agx.photos, e.check_error_ev
            ),
            None => format!(
                "{name}: darktable's kept (changed on {} of {})",
                e.changed, agx.photos
            ),
        };
        let _ = writeln!(
            h,
            "<p>AgX range, your usual: {}; {}.</p>",
            esc(&end("black", &agx.black)),
            esc(&end("white", &agx.white))
        );
    }
    for module in &taste.usual {
        let _ = writeln!(
            h,
            "<p>{} as you usually set it, from {} edits.</p>",
            esc(&module.operation),
            module.photos
        );
    }
    if let Some(mask) = &taste.tone_mask {
        let how = |m: &pe_taste::MaskSetting| {
            if m.uses_port() {
                format!(
                    "per photo, darktable's picker with your offset {:+.2} (leave-one-out error {:.2} EV; your usual value: {:.2} EV)",
                    m.offset, m.port_error, m.usual_error
                )
            } else {
                format!(
                    "your usual {:+.2} (leave-one-out error {:.2}; darktable's picker: {:.2})",
                    m.usual, m.usual_error, m.port_error
                )
            }
        };
        let _ = writeln!(
            h,
            "<p>Tone equalizer mask exposure: {}; contrast: {}.</p>",
            esc(&how(&mask.exposure)),
            esc(&how(&mask.contrast))
        );
    }
    h.push_str("<table>\n");
    for style in &taste.styles {
        let _ = writeln!(
            h,
            "<tr><td class=\"n\">{}</td><td>{}</td></tr>",
            style.photos.len(),
            style
                .style
                .as_deref()
                .map_or_else(|| "<em>no style</em>".to_owned(), esc)
        );
    }
    h.push_str("</table>\n");
    let check = style_check(taste);
    let _ = writeln!(
        h,
        "<p>Style rule on your own edits, each left out in turn: {} of {} as you chose, {} wrong \
         style, {} styled edits left unstyled.</p>\n</section>",
        check.right, check.photos, check.wrong, check.missed
    );
}

fn photo_section(h: &mut String, i: usize, o: &Outcome) {
    let d = &o.decision;
    let (class, label) = if d.edit_by_hand() {
        ("look", "look at by hand")
    } else {
        ("ok", "ok")
    };
    let _ = writeln!(
        h,
        "<section class=\"box photo\" id=\"photo-{i}\">\n<h2>{}<span class=\"badge {class}\">{label}</span></h2>",
        esc(&o.raw.display().to_string())
    );
    let _ = writeln!(
        h,
        "<p class=\"muted\">{} · confidence {:.0} %{}</p>",
        esc(&d.camera),
        d.confidence * 100.0,
        o.sidecar.as_ref().map_or(String::new(), |s| format!(
            " · sidecar <code>{}</code>",
            esc(&s.display().to_string())
        ))
    );
    if let Some(p) = &o.previews {
        h.push_str("<div class=\"pair\">\n");
        for (path, caption) in [
            (&p.before, "Before: darktable's import"),
            (&p.after, "After: dtpilot's sidecar"),
        ] {
            let url = url_path(path);
            let _ = writeln!(
                h,
                "<figure><a href=\"{url}\"><img src=\"{url}\" loading=\"lazy\" alt=\"{caption}\"></a>\
                 <figcaption>{caption}</figcaption></figure>"
            );
        }
        h.push_str("</div>\n");
    }

    h.push_str("<dl>\n");
    if let Some(e) = &d.exposure {
        let bias = e.slider - e.applied;
        let _ = write!(
            h,
            "<dt>Exposure</dt><dd>{:+.2} EV{}{}",
            e.applied,
            if bias.abs() > 0.005 {
                format!(
                    " (slider {:+.2} EV: the camera's {:+.2} EV compensation is taken out)",
                    e.slider, bias
                )
            } else {
                String::new()
            },
            if e.guarded {
                ", changed by a guard"
            } else {
                ""
            }
        );
        list(h, &e.reasons);
        h.push_str("</dd>\n");
    }
    if !d.white_balance.is_empty() {
        let _ = writeln!(
            h,
            "<dt>White balance</dt><dd>{}{}</dd>",
            esc(&d.white_balance),
            o.white_balance_k.map_or(String::new(), |k| format!(
                ": color calibration's illuminant at {k:.0} K"
            ))
        );
    }
    if let Some(a) = &o.agx {
        let _ = writeln!(
            h,
            "<dt>AgX range</dt><dd>black {:+.2} EV, white {:+.2} EV, pivot {:.3}<br>\
             <span class=\"muted\">{}</span></dd>",
            a.black_ev,
            a.white_ev,
            a.pivot_x,
            esc(&d.agx.reason)
        );
    } else if !d.agx.reason.is_empty() {
        let _ = writeln!(h, "<dt>AgX range</dt><dd>{}</dd>", esc(&d.agx.reason));
    }
    if !d.modules.is_empty() {
        h.push_str("<dt>Your usual</dt><dd>");
        for m in &d.modules {
            let added = o.modules.contains(&m.operation);
            let _ = write!(
                h,
                "<div><strong>{}</strong>{}: {}</div>",
                esc(&m.operation),
                if added { "" } else { " (left to the style)" },
                esc(&m.reason)
            );
        }
        h.push_str("</dd>\n");
    }
    if let Some(harmony) = &o.harmony {
        let _ = writeln!(
            h,
            "<dt>Color harmony</dt><dd>{} at {:.0}°, pull {:.2}</dd>",
            esc(&harmony.rule),
            harmony.anchor_degrees,
            harmony.pull_strength
        );
    }
    let _ = write!(
        h,
        "<dt>Style</dt><dd>{}",
        d.style.chosen.as_deref().map_or_else(
            || "none".to_owned(),
            |s| format!("<strong>{}</strong>", esc(s))
        )
    );
    if !d.style.reason.is_empty() {
        let _ = write!(h, ": {}", esc(&d.style.reason));
    }
    if let Some((name, distance)) = &d.style.runner_up {
        let _ = write!(
            h,
            "<br><span class=\"muted\">runner-up: {} (distance {distance:.2})</span>",
            esc(name)
        );
    }
    h.push_str("</dd>\n");
    if !o.style_modules.is_empty() || !o.style_skipped_modules.is_empty() {
        let _ = writeln!(
            h,
            "<dt>Style modules</dt><dd>{}</dd>\n<dt>Left out</dt><dd>{}</dd>",
            join_or_none(&o.style_modules),
            if o.style_skipped_modules.is_empty() {
                "none".to_owned()
            } else {
                format!(
                    "{} (camera-specific)",
                    esc(&o.style_skipped_modules.join(", "))
                )
            }
        );
    }
    if let Some(r) = &o.review {
        let _ = write!(h, "<dt>AI review</dt><dd>");
        match &r.error {
            Some(error) => {
                let _ = write!(h, "no review: {}", esc(error));
            }
            None if r.findings.is_empty() => h.push_str("nothing wrong found"),
            None => {
                let found: Vec<String> = r
                    .findings
                    .iter()
                    .map(|f| format!("<strong>{}</strong>: {}", f.issue.label(), esc(&f.note)))
                    .collect();
                h.push_str(&found.join("<br>"));
            }
        }
        let _ = writeln!(
            h,
            " <span class=\"muted\">({}; only a note, nothing was changed)</span></dd>",
            esc(&r.model)
        );
    }
    if let Some(p) = &o.look_pick {
        let _ = writeln!(
            h,
            "<dt>Look picked</dt><dd>{} ({}: {})</dd>",
            p.reference.as_ref().map_or("none".to_owned(), |r| esc(&r
                .file_name()
                .unwrap_or_default()
                .to_string_lossy())),
            match p.by {
                PickedBy::Ai => "by the AI's scene",
                PickedBy::Rules => "by the rules",
            },
            esc(&p.reason)
        );
    }
    if let Some(l) = &o.look {
        let _ = write!(
            h,
            "<dt>Look</dt><dd>toward {} at strength {:.2}: look distance {:.2} → {:.2} \
             (to its target {:.2}; {} renders)",
            esc(&l
                .reference
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()),
            l.strength,
            l.before,
            l.after,
            l.to_target,
            l.renders
        );
        if l.changes.is_empty() {
            h.push_str(
                "<br><span class=\"muted\">nothing changed: the edit was already closest</span>",
            );
        }
        list(h, &l.changes);
        h.push_str("</dd>\n");
    }
    if !d.nearest.is_empty() {
        let near: Vec<String> = d
            .nearest
            .iter()
            .map(|n| {
                format!(
                    "{} ({}, exposure {}, distance {:.1})",
                    esc(n.sidecar.trim_end_matches(".xmp")),
                    esc(n.style.as_deref().unwrap_or("no style")),
                    n.applied_exposure
                        .map_or("not set".to_owned(), |e| format!("{e:+.2} EV")),
                    n.distance
                )
            })
            .collect();
        let _ = writeln!(
            h,
            "<dt>Your closest past edits</dt><dd>{}<br><span class=\"muted\">A start for fine-tuning: \
             in darktable, select one, history stack → selective copy, then paste onto this photo.</span></dd>",
            near.join("<br>")
        );
    }
    h.push_str("<dt>Flags</dt><dd>");
    if d.flags.is_empty() {
        h.push_str("none");
    } else {
        list(h, &d.flags);
    }
    h.push_str("</dd>\n</dl>\n</section>\n");
}

fn list(h: &mut String, items: &[String]) {
    if items.is_empty() {
        return;
    }
    h.push_str("<ul>");
    for item in items {
        let _ = write!(h, "<li>{}</li>", esc(item));
    }
    h.push_str("</ul>");
}

fn join_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_owned()
    } else {
        esc(&items.join(", "))
    }
}

/// Escapes text for HTML content and attribute values.
pub(crate) fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A relative path as a URL path: every byte outside the unreserved set (and `/`) percent-encoded.
pub(crate) fn url_path(path: &Path) -> String {
    let text = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pe_autopilot::Previews;
    use pe_autopilot::decide::{AgxDecision, Decision, ExposureDecision, StyleDecision};
    use std::path::PathBuf;

    fn outcome(raw: &str, confidence: f64, skipped: bool) -> Outcome {
        let previews = (!skipped).then(|| crate::preview_paths(Path::new(raw)));
        Outcome {
            raw: raw.into(),
            sha256: "0".repeat(64),
            sidecar: (!skipped).then(|| PathBuf::from(format!("{raw}.xmp"))),
            decision: Decision {
                file_name: raw.rsplit('/').next().unwrap().into(),
                camera: "SONY ILCE-6700".into(),
                exposure: (!skipped).then(|| ExposureDecision {
                    applied: 1.1,
                    slider: 0.8,
                    reasons: vec!["your usual push".into()],
                    guarded: false,
                }),
                white_balance: if skipped {
                    String::new()
                } else {
                    "darktable's detection kept".into()
                },
                white_balance_shift: (!skipped).then_some(-8.0),
                style: StyleDecision {
                    chosen: (confidence > 0.9).then(|| "Cloudy outdoor warmify".into()),
                    runner_up: Some(("Chrome It!".into(), 3.25)),
                    reason: "close to the photos it was used on".into(),
                },
                agx: AgxDecision {
                    black_ev: (!skipped).then_some(-4.9),
                    white_ev: None,
                    reason: "black -4.90 EV, your usual".into(),
                },
                modules: if skipped {
                    vec![]
                } else {
                    vec![pe_autopilot::ModuleDecision {
                        operation: "toneequal".into(),
                        overrides: vec![("exposure_boost".into(), -2.1)],
                        reason: "your usual settings, from 21 of your 31 edits".into(),
                    }]
                },
                nearest: if skipped {
                    vec![]
                } else {
                    vec![pe_taste::NearPhoto {
                        sidecar: "2026/Train-Vertical-1.ARW.xmp".into(),
                        distance: 1.23,
                        style: None,
                        applied_exposure: Some(0.49),
                    }]
                },
                confidence,
                flags: if skipped {
                    vec!["skipped: Apple ProRAW".into()]
                } else if confidence < 0.5 {
                    vec!["very dark frame: night or underexposed".into()]
                } else {
                    vec![]
                },
            },
            style_modules: if confidence > 0.9 {
                vec!["filmic".into(), "shadhi".into()]
            } else {
                vec![]
            },
            style_skipped_modules: if confidence > 0.9 {
                vec!["temperature".into()]
            } else {
                vec![]
            },
            modules: if skipped {
                vec![]
            } else {
                vec!["toneequal".into()]
            },
            white_balance_k: (!skipped).then_some(5321.0),
            harmony: (!skipped).then(|| pe_autopilot::HarmonyUse {
                rule: "complementary".into(),
                anchor_degrees: 233.4,
                pull_strength: 0.2,
            }),
            look: (!skipped && confidence > 0.9).then(|| pe_autopilot::LookMatch {
                reference: "/refs/night.jpg".into(),
                strength: 0.5,
                before: 4.2,
                after: 2.6,
                to_target: 0.7,
                changes: vec!["AgX contrast 2.10 → 2.45".into()],
                renders: 61,
            }),
            look_pick: (!skipped && confidence > 0.9).then(|| pe_autopilot::LookPick {
                reference: Some("/refs/night.jpg".into()),
                by: PickedBy::Ai,
                reason: "low light outdoor street at EV 5.3".into(),
            }),
            review: (!skipped && confidence > 0.9).then(|| pe_autopilot::review::Review {
                findings: vec![pe_autopilot::review::Finding {
                    issue: pe_autopilot::review::Issue::SubjectInShadow,
                    note: "The <man> on the right.".into(),
                }],
                model: "gemma".into(),
                error: None,
            }),
            agx: (!skipped).then_some(pe_taste::AgxRange {
                black_ev: -4.9,
                white_ev: 6.5,
                pivot_x: 0.43,
            }),
            previews: previews.map(|p| Previews {
                before: p.before,
                after: p.after,
            }),
        }
    }

    fn page(outcomes: &[Outcome]) -> String {
        render_html(&ReportInput {
            folder: Path::new("/photos/in"),
            generated: "2026-12-13T10:00:00Z".into(),
            taste: None,
            outcomes,
        })
    }

    #[test]
    fn every_photo_and_both_lists_are_in_the_page() {
        let outcomes = [
            outcome("trip/Peak & <sky>.ARW", 0.95, false),
            outcome("night/Street.ARW", 0.3, false),
            outcome("photo-73.DNG", 0.0, true),
        ];
        let h = page(&outcomes);
        assert!(h.starts_with("<!DOCTYPE html>"));
        assert!(h.contains("3 photos"));
        assert!(h.contains("2 sidecars written"));
        assert!(h.contains("1 to look at by hand"));
        assert!(h.contains("1 skipped"));
        // Escaped text, percent-encoded links.
        assert!(h.contains("trip/Peak &amp; &lt;sky&gt;.ARW"));
        assert!(!h.contains("<sky>"));
        assert!(h.contains("src=\"previews/trip/Peak%20%26%20%3Csky%3E_ARW-before.jpg\""));
        assert!(h.contains("previews/trip/Peak%20%26%20%3Csky%3E_ARW-after.jpg"));
        // Look at by hand links to the photo; skipped files are listed with their reason.
        assert!(h.contains("<a href=\"#photo-1\">night/Street.ARW</a>: confidence 30 %"));
        assert!(h.contains("<li>photo-73.DNG: skipped: Apple ProRAW</li>"));
        assert!(
            !h.contains("id=\"photo-2\""),
            "no section for a skipped photo"
        );
        // Decisions.
        assert!(h.contains("+1.10 EV (slider +0.80 EV: the camera's -0.30 EV compensation"));
        assert!(h.contains("<strong>Cloudy outdoor warmify</strong>"));
        assert!(h.contains("runner-up: Chrome It! (distance 3.25)"));
        assert!(h.contains("filmic, shadhi"));
        assert!(h.contains("temperature (camera-specific)"));
        assert!(h.contains("black -4.90 EV, white +6.50 EV, pivot 0.430"));
        assert!(h.contains("black -4.90 EV, your usual"));
        assert!(h.contains("<dt>Color harmony</dt><dd>complementary at 233°, pull 0.20</dd>"));
        assert!(
            h.contains(": color calibration's illuminant at 5321 K</dd>"),
            "{h}"
        );
        assert!(h.contains("<dt>Your closest past edits</dt><dd>2026/Train-Vertical-1.ARW (no style, exposure +0.49 EV, distance 1.2)"), "{h}");
        assert!(
            h.contains("<strong>toneequal</strong>: your usual settings, from 21 of your 31 edits")
        );
        assert!(h.contains(
            "<dt>Look</dt><dd>toward night.jpg at strength 0.50: look distance 4.20 → 2.60 \
             (to its target 0.70; 61 renders)"
        ));
        assert!(h.contains("AgX contrast 2.10 → 2.45"));
        assert_eq!(h.matches("<dt>Look</dt>").count(), 1);
        assert!(h.contains(
            "<dt>Look picked</dt><dd>night.jpg (by the AI's scene: low light outdoor street at EV 5.3)"
        ));
        assert_eq!(h.matches("<dt>Look picked</dt>").count(), 1);
        assert!(h.contains(
            "<dt>AI review</dt><dd><strong>subject lost in shadow</strong>: The &lt;man&gt; on the right."
        ));
        assert_eq!(h.matches("<dt>AI review</dt>").count(), 1);
        assert!(h.contains("No taste given"));
        assert!(h.contains("darktable reads sidecars only on"));
        // Self-contained: no external assets or scripts.
        assert!(!h.contains("http://") && !h.contains("https://"));
        assert!(!h.contains("<script"));
        assert!(!h.contains("<link"));
    }

    #[test]
    fn decisions_json_round_trips_into_the_same_page() {
        let outcomes = vec![
            outcome("a.ARW", 0.8, false),
            outcome("IMG_1.DNG", 0.0, true),
        ];
        let json = serde_json::to_string(&outcomes).unwrap();
        let back: Vec<Outcome> = serde_json::from_str(&json).unwrap();
        assert_eq!(page(&back), page(&outcomes));
    }

    #[test]
    fn the_header_summarises_the_taste_and_the_style_check() {
        use pe_taste::taste::WhiteBalanceTaste;
        use pe_taste::{ExposureTaste, Features, PhotoRecord, StyleTaste};
        let record = |style: Option<&str>| PhotoRecord {
            sidecar: "x.ARW.xmp".into(),
            camera: "SONY ILCE-6000".into(),
            style: style.map(str::to_owned),
            features: Features::default(),
            applied_exposure: Some(1.0),
        };
        let taste = Taste {
            photos: 44,
            edited: 31,
            exposure: Some(ExposureTaste {
                samples: 31,
                intercept: 1.1,
                slope: 0.0,
                residual_ev: 0.54,
                result_key_ev: [-4.4, -2.2, -0.7],
                highlight_ev: 3.8,
            }),
            white_balance: WhiteBalanceTaste {
                samples: 31,
                kept: 14,
                median_shift_mired: 0.0,
                spread_mired: 7.0,
            },
            styles: vec![
                StyleTaste {
                    style: None,
                    photos: vec![String::new(); 2],
                    centroid: Features::default(),
                },
                StyleTaste {
                    style: Some("Chrome It!".into()),
                    photos: vec![String::new()],
                    centroid: Features::default(),
                },
            ],
            modules: vec![],
            records: vec![record(None), record(None), record(Some("Chrome It!"))],
            agx: Some(pe_taste::AgxTaste {
                photos: 31,
                black: pe_taste::AgxEnd {
                    changed: 24,
                    median_ev: -4.91,
                    spread_ev: 0.6,
                    check_error_ev: 1.2,
                },
                white: pe_taste::AgxEnd {
                    changed: 10,
                    median_ev: 4.8,
                    spread_ev: 0.6,
                    check_error_ev: 0.9,
                },
            }),
            usual: vec![],
            tone_mask: Some(pe_taste::MaskTaste {
                exposure: pe_taste::MaskSetting {
                    samples: 19,
                    offset: -0.56,
                    port_error: 0.44,
                    usual: -2.25,
                    usual_error: 0.96,
                },
                contrast: pe_taste::MaskSetting {
                    samples: 18,
                    offset: 0.24,
                    port_error: 0.19,
                    usual: 0.12,
                    usual_error: 0.19,
                },
            }),
        };
        let h = render_html(&ReportInput {
            folder: Path::new("/photos/in"),
            generated: "2026-12-13T10:00:00Z".into(),
            taste: Some(&taste),
            outcomes: &[outcome("a.ARW", 0.8, false)],
        });
        assert!(h.contains("Learned from 44 past sidecars, 31 of them edited"));
        assert!(
            h.contains("Exposure: +1.10 EV +0.00 × key, from 31 photos, typical error 0.54 EV")
        );
        assert!(h.contains("darktable's kept on 14 of 31"));
        assert!(h.contains("<td class=\"n\">2</td><td><em>no style</em></td>"));
        assert!(h.contains("<td>Chrome It!</td>"));
        // Identical features, so the rule picks no style: 2 right, the styled edit missed.
        assert!(h.contains("2 of 3 as you chose, 0 wrong style, 1 styled edits left unstyled"));
        assert!(!h.contains("No taste given"));
        assert!(h.contains("Tone equalizer mask exposure: per photo, darktable&#39;s picker with your offset -0.56 (leave-one-out error 0.44 EV; your usual value: 0.96 EV); contrast: your usual +0.12"), "{h}");
        assert!(h.contains("AgX range, your usual: black -4.91 EV (changed on 24 of 31, leave-one-out error 1.20 EV); white: darktable&#39;s kept (changed on 10 of 31)."), "{h}");
    }

    #[test]
    fn urls_and_escapes() {
        assert_eq!(
            url_path(Path::new("previews/a b/ü.jpg")),
            "previews/a%20b/%C3%BC.jpg"
        );
        assert_eq!(esc("a\"b'c"), "a&quot;b&#39;c");
    }
}
