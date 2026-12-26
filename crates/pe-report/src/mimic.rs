//! `dtpilot mimic`'s page: the reference, each photo as darktable imports it and with the fitted
//! style, the look distances, the style's settings, and how to import the style into darktable.

use std::fmt::Write as _;
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use pe_core::color::linear_to_srgb;
use pe_metrics::LinearImage;
use serde::{Deserialize, Serialize};

use crate::html::{esc, url_path};

pub const MIMIC_FILE: &str = "mimic.json";
pub const MIMIC_REPORT: &str = "mimic.html";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhotoScore {
    pub raw: PathBuf,
    /// Look distance to the reference as darktable imports the photo, and with the style.
    pub darktable: f64,
    pub style: f64,
    pub import_preview: PathBuf,
    pub style_preview: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mimic {
    pub reference: PathBuf,
    pub name: String,
    /// The `.dtstyle`, relative to the output folder.
    pub style_file: PathBuf,
    pub generated: String,
    pub settings: Vec<String>,
    pub evaluations: usize,
    /// The search's best mean distance, and the written style's when rendered again.
    pub fitted_score: f64,
    /// The mean distance after the first search stage (tone and tint), to show what the later
    /// stages added.
    #[serde(default)]
    pub tone_and_tint_score: Option<f64>,
    /// The mean distance after the second stage (the brightest areas).
    #[serde(default)]
    pub highlights_score: Option<f64>,
    /// After the color equalizer and the vignette stages; the grain stage's is
    /// `fitted_score`, measured on larger renders.
    #[serde(default)]
    pub color_equalizer_score: Option<f64>,
    #[serde(default)]
    pub vignette_score: Option<f64>,
    pub darktable_score: f64,
    pub style_score: f64,
    pub photos: Vec<PhotoScore>,
}

impl Mimic {
    /// The written style, read back and rendered again, scores as the search found
    /// (Phase 3's done criterion; darktable renders the same settings the same way).
    pub fn reproduced(&self) -> bool {
        (self.style_score - self.fitted_score).abs() < 1e-6
    }
}

/// A small sRGB JPEG of the reference for the page, at most `edge` pixels on its long side.
pub fn reference_preview(image: &LinearImage, edge: usize) -> Result<Vec<u8>> {
    ensure!(image.width > 0 && image.height > 0, "empty reference");
    let factor = image.width.max(image.height).div_ceil(edge).max(1);
    let small = image.downscale(factor);
    let rgb: Vec<u8> = small
        .pixels
        .iter()
        .flat_map(|p| p.map(|v| (linear_to_srgb(v.clamp(0.0, 1.0)) * 255.0).round() as u8))
        .collect();
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 88)
        .encode(
            &rgb,
            small.width as u16,
            small.height as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .context("JPEG encoding failed")?;
    Ok(jpeg)
}

pub fn render_mimic(m: &Mimic) -> String {
    let mut h = String::new();
    h.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    h.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    let _ = writeln!(h, "<title>dtpilot mimic: {}</title>\n<style>", esc(&m.name));
    h.push_str(STYLE);
    h.push_str("</style>\n</head>\n<body>\n<main>\n");
    let _ = writeln!(
        h,
        "<h1>Style “{}”</h1>\n<p class=\"muted\">The look of {} · {}</p>",
        esc(&m.name),
        esc(&m.reference.display().to_string()),
        esc(&m.generated)
    );
    let _ = writeln!(
        h,
        "<section class=\"box\">\n<p>Look distance to the reference, mean over {} photos (lower is \
         closer): darktable's look <strong>{:.2}</strong>, with the style <strong>{:.2}</strong>.</p>\n\
         <p class=\"muted\">{} renders of each photo searched. The style was written, read back and \
         rendered again: {}.</p>\n{}<p>Settings: {}</p>\n<p>To use it: darktable → lighttable → styles → \
         import → <code>{}</code>; then apply it to photos like any style.</p>\n</section>",
        m.photos.len(),
        m.darktable_score,
        m.style_score,
        m.evaluations,
        if m.reproduced() {
            "same score as the search"
        } else {
            "a different score from the search: check the style by hand"
        },
        stages(m),
        esc(&m.settings.join("; ")),
        esc(&m.style_file.display().to_string())
    );
    let _ = writeln!(
        h,
        "<figure class=\"reference\"><img src=\"previews/reference.jpg\" alt=\"\"><figcaption>Reference\
         </figcaption></figure>"
    );
    for p in &m.photos {
        let _ = writeln!(
            h,
            "<section class=\"photo\">\n<h2>{}</h2>\n<div class=\"pair\"><figure><img src=\"{}\" \
             loading=\"lazy\" alt=\"\"><figcaption>darktable's look · {:.2}</figcaption></figure>\
             <figure><img src=\"{}\" loading=\"lazy\" alt=\"\"><figcaption>with the style · {:.2}\
             </figcaption></figure></div>\n</section>",
            esc(&p.raw.display().to_string()),
            url_path(&p.import_preview),
            p.darktable,
            url_path(&p.style_preview),
            p.style
        );
    }
    h.push_str("</main>\n</body>\n</html>\n");
    h
}

const STYLE: &str = "
:root { color-scheme: dark; }
body { margin: 0; padding: 1.5rem; background: #262626; color: #ddd; font: 15px/1.5 system-ui, sans-serif; }
main { max-width: 1400px; margin: 0 auto; }
.muted { color: #9a9a9a; }
code { background: #333; padding: 0 .3em; border-radius: 3px; }
.box { background: #303030; border: 1px solid #444; border-radius: 6px; padding: 1rem 1.2rem; margin: 1rem 0; }
figure { margin: 0; }
figcaption { color: #9a9a9a; font-size: 13px; margin-top: .3rem; }
img { width: 100%; height: auto; display: block; border-radius: 3px; }
.reference { max-width: 680px; margin: 1rem 0 2rem; }
.pair { display: grid; grid-template-columns: 1fr 1fr; gap: 1rem; }
h2 { font-size: 16px; font-weight: 600; margin: 2rem 0 .6rem; }
";

/// The distance after each search stage, as far as the run recorded them.
fn stages(m: &Mimic) -> String {
    let Some(t) = m.tone_and_tint_score else {
        return String::new();
    };
    let mut parts = vec![format!("tone and tint alone (first stage): {t:.2}")];
    if let Some(h) = m.highlights_score {
        parts.push(format!("with the brightest areas darkened: {h:.2}"));
    }
    match (m.color_equalizer_score, m.vignette_score) {
        (Some(c), Some(v)) => {
            parts.push(format!(
                "with the color equalizer's saturation by hue: {c:.2}"
            ));
            parts.push(format!("with the vignette: {v:.2}"));
            parts.push(format!(
                "with the grain (last stage, on larger renders): {:.2}",
                m.fitted_score
            ));
        }
        _ => parts.push(format!(
            "with the color equalizer's saturation by hue (last stage): {:.2}",
            m.fitted_score
        )),
    }
    let mut text = parts.join("; ");
    text[..1].make_ascii_uppercase();
    format!("<p class=\"muted\">{text}.</p>\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_shows_the_scores_and_how_to_import() {
        let m = Mimic {
            reference: "/looks/Golden <Gai>.jpg".into(),
            name: "Night & neon".into(),
            style_file: "Night & neon.dtstyle".into(),
            generated: "2026-12-13T00:00:00Z".into(),
            settings: vec!["AgX contrast +3.100".into()],
            evaluations: 87,
            fitted_score: 4.25,
            tone_and_tint_score: Some(4.5),
            highlights_score: Some(4.375),
            color_equalizer_score: None,
            vignette_score: None,
            darktable_score: 9.5,
            style_score: 4.25,
            photos: vec![PhotoScore {
                raw: "/p/a.ARW".into(),
                darktable: 9.5,
                style: 4.25,
                import_preview: "previews/01-import.jpg".into(),
                style_preview: "previews/01-style.jpg".into(),
            }],
        };
        assert!(m.reproduced());
        let h = render_mimic(&m);
        assert!(h.contains("Style “Night &amp; neon”"));
        assert!(h.contains(
            "darktable's look <strong>9.50</strong>, with the style <strong>4.25</strong>"
        ));
        assert!(h.contains("same score as the search"));
        assert!(h.contains(
            "Tone and tint alone (first stage): 4.50; with the brightest areas darkened: 4.38; \
             with the color equalizer's saturation by hue (last stage): 4.25."
        ));
        let v4 = Mimic {
            color_equalizer_score: Some(4.3),
            vignette_score: Some(4.2),
            ..m.clone()
        };
        assert!(render_mimic(&v4).contains(
            "by hue: 4.30; with the vignette: 4.20; with the grain (last stage, on larger \
             renders): 4.25."
        ));
        let v2 = Mimic {
            highlights_score: None,
            ..m.clone()
        };
        assert!(render_mimic(&v2).contains("first stage): 4.50; with the color"));
        assert!(h.contains("Golden &lt;Gai&gt;.jpg"));
        assert!(h.contains("<code>Night &amp; neon.dtstyle</code>"));
        assert!(h.contains("src=\"previews/01-style.jpg\""));
        assert!(!h.contains("http"));
        let v1 = Mimic {
            tone_and_tint_score: None,
            ..m.clone()
        };
        assert!(!render_mimic(&v1).contains("first stage"));
        let off = Mimic {
            style_score: 4.3,
            ..m
        };
        assert!(render_mimic(&off).contains("check the style by hand"));
    }

    #[test]
    fn the_reference_preview_is_a_small_jpeg() {
        let image =
            LinearImage::from_fn(300, 200, |x, y| [x as f32 / 300.0, y as f32 / 200.0, 0.5]);
        let jpeg = reference_preview(&image, 100).unwrap();
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
    }
}
