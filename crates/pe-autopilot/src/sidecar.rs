//! The sidecar for a photo: darktable's own import sidecar (its defaults and the owner's auto
//! presets) with the decided entries appended, as darktable would append them, and tags.

use anyhow::{Context, Result, ensure};
use pe_darktable::write::append_history;
use pe_darktable::xmpdoc::{Array, ArrayKind, Document, Item};
use pe_darktable::{HistoryItem, Sidecar, Style, Value, layouts};

use pe_taste::{AgxRange, Taste};

use crate::decide::Decision;

/// Modules tied to one camera or one frame, never taken from a style (CLAUDE.md, hard rules).
pub const CAMERA_MODULES: [&str; 13] = [
    "rawprepare",
    "demosaic",
    "lens",
    "temperature",
    "highlights",
    "colorin",
    "colorout",
    "gamma",
    "flip",
    "crop",
    "clipping",
    "cacorrect",
    "hotpixels",
];

pub use pe_taste::past::{DTPILOT_TAG, LOOK_TAG};

const NAMESPACES: [(&str, &str); 2] = [
    ("dc", "http://purl.org/dc/elements/1.1/"),
    ("lr", "http://ns.adobe.com/lightroom/1.0/"),
];

/// What was taken from a style and what was left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleUse {
    pub applied: Vec<String>,
    /// Camera-specific modules left out.
    pub skipped: Vec<String>,
    /// AgX's range as written (`None`: AgX not changed, or not in the sidecar to change).
    pub agx: Option<AgxRange>,
    /// Modules added with the owner's usual settings.
    pub modules: Vec<String>,
    /// Color calibration's new illuminant temperature, in K, when the white balance was shifted.
    pub white_balance_k: Option<f64>,
}

/// The entries of the decided modules, from the taste's usual settings. A module the style sets
/// is left to the style.
pub fn module_entries(
    decision: &Decision,
    taste: Option<&Taste>,
    style: Option<&Style>,
) -> Result<Vec<HistoryItem>> {
    let Some(taste) = taste else {
        return Ok(vec![]);
    };
    let mut entries = Vec::new();
    for module in &decision.modules {
        if style.is_some_and(|s| s.items.iter().any(|i| i.operation == module.operation)) {
            continue;
        }
        let usual = taste
            .usual
            .iter()
            .find(|u| u.operation == module.operation)
            .with_context(|| format!("the taste has no usual {}", module.operation))?;
        let overrides: Vec<(&str, f64)> = module
            .overrides
            .iter()
            .map(|(n, v)| (n.as_str(), *v))
            .collect();
        entries.push(usual.entry(&overrides)?);
    }
    Ok(entries)
}

/// Builds the sidecar text: `template` is darktable's import sidecar for this photo; `style` is
/// the chosen style (`decision.style.chosen`), if any; `modules` are the decided modules' entries
/// ([`module_entries`]).
pub fn build_sidecar(
    template: &str,
    decision: &Decision,
    style: Option<&Style>,
    modules: &[HistoryItem],
) -> Result<(String, StyleUse)> {
    let exposure = decision
        .exposure
        .as_ref()
        .context("no exposure decided: the photo is not supported")?;
    let mut document = Document::parse(template).context("darktable's import sidecar")?;
    let sidecar = Sidecar::parse(template).context("darktable's import sidecar")?;
    let state = sidecar.modules();

    let mut entries: Vec<HistoryItem> = Vec::new();
    let mut used = StyleUse::default();
    if let Some(style) = style {
        ensure!(
            decision.style.chosen.as_deref() == Some(style.name.as_str()),
            "style {} was not the one decided",
            style.name
        );
        entries.extend(style_entries(style, &mut used));
    }

    // AgX's range on the AgX the photo has at this point (the style's, if it brought one).
    if decision.agx.changes()
        && let Some(base) = entries
            .iter()
            .rev()
            .chain(state.iter().rev())
            .find(|m| m.operation == "agx" && m.multi_priority == 0)
    {
        let range = AgxRange::of(base)?;
        let tuned = range.with_points(
            decision.agx.black_ev.unwrap_or(range.black_ev),
            decision.agx.white_ev.unwrap_or(range.white_ev),
        );
        let mut entry = tuned.apply_to(base)?;
        entry.multi_name = if base.multi_name_hand_edited {
            base.multi_name.clone()
        } else {
            String::new()
        };
        entries.push(entry);
        used.agx = Some(tuned);
    }

    // The owner's white-balance shift on darktable's detected illuminant; a style that sets color
    // calibration keeps its own.
    if let Some(shift) = decision.white_balance_shift
        && !entries.iter().any(|e| e.operation == "channelmixerrgb")
        && let Some(base) = state
            .iter()
            .find(|m| m.operation == "channelmixerrgb" && m.multi_priority == 0 && m.enabled)
        && let Some((mut entry, k)) = pe_taste::whitebalance::shift_illuminant(base, shift)?
    {
        entry.multi_name = if base.multi_name_hand_edited {
            base.multi_name.clone()
        } else {
            String::new()
        };
        entries.push(entry);
        used.white_balance_k = Some(k);
    }

    for module in modules {
        used.modules.push(module.operation.clone());
        entries.push(module.clone());
    }

    // Exposure last, so it is what the photo ends with even if the style had its own.
    let base = state
        .iter()
        .find(|m| m.operation == "exposure" && m.multi_priority == 0)
        .context("darktable's import sidecar has no exposure module (is the scene-referred workflow on?)")?;
    let mut fields = base.decode()?;
    let slot = fields
        .0
        .iter_mut()
        .find(|(name, _)| name == "exposure")
        .context("exposure has no `exposure` field")?;
    slot.1 = Value::Float(exposure.slider as f32);
    let params =
        layouts().encode_params_onto("exposure", base.version, Some(&base.params), &fields)?;
    entries.push(HistoryItem {
        num: 0,
        operation: "exposure".into(),
        enabled: true,
        version: base.version,
        params,
        blend_version: base.blend_version,
        blend_params: base.blend_params.clone(),
        multi_priority: 0,
        multi_name: String::new(),
        multi_name_hand_edited: false,
    });

    append_history(&mut document, &entries)?;
    let mut tags = vec!["darktable|changed".to_owned(), DTPILOT_TAG.to_owned()];
    if let Some(style) = style {
        tags.push(format!("darktable|style|{}", style.name));
    }
    add_tags(&mut document, &tags);
    Ok((document.to_xml(), used))
}

/// A style's items as darktable appends them (ordered by operation and instance, unnamed),
/// camera-specific modules left out.
fn style_entries(style: &Style, used: &mut StyleUse) -> Vec<HistoryItem> {
    let mut items: Vec<&HistoryItem> = style.items.iter().collect();
    items.sort_by(|a, b| {
        (a.operation.as_str(), a.multi_priority).cmp(&(b.operation.as_str(), b.multi_priority))
    });
    let mut entries = Vec::new();
    for item in items {
        if CAMERA_MODULES.contains(&item.operation.as_str()) {
            used.skipped.push(item.operation.clone());
            continue;
        }
        let mut entry = item.clone();
        entry.multi_name = if item.multi_name_hand_edited {
            item.multi_name.clone()
        } else {
            String::new()
        };
        used.applied.push(entry.label());
        entries.push(entry);
    }
    entries
}

/// darktable's import sidecar with only a style applied, as `darktable-cli --style` applies it
/// to a RAW: what style mimic renders (Phase 3). Tagged with the style, as darktable does.
pub fn apply_style(template: &str, style: &Style) -> Result<(String, StyleUse)> {
    let mut document = Document::parse(template).context("darktable's import sidecar")?;
    let mut used = StyleUse::default();
    let entries = style_entries(style, &mut used);
    append_history(&mut document, &entries)?;
    add_tags(
        &mut document,
        &[
            "darktable|changed".to_owned(),
            format!("darktable|style|{}", style.name),
        ],
    );
    Ok((document.to_xml(), used))
}

/// A sidecar with look matching's entries appended (Phase 3, `autopilot --look`), tagged
/// `dtpilot|look`. Nothing changes when there are no entries.
pub fn append_look(sidecar: &str, entries: &[HistoryItem]) -> Result<String> {
    if entries.is_empty() {
        return Ok(sidecar.to_owned());
    }
    let mut document = Document::parse(sidecar).context("dtpilot's sidecar")?;
    append_history(&mut document, entries)?;
    add_tags(
        &mut document,
        &["darktable|changed".to_owned(), LOOK_TAG.to_owned()],
    );
    Ok(document.to_xml())
}

/// Adds tags as darktable writes them: full paths in `lr:hierarchicalSubject`, and every path
/// component in `dc:subject`, each sorted and without duplicates.
fn add_tags(document: &mut Document, tags: &[String]) {
    for (prefix, uri) in NAMESPACES {
        if !document.namespaces.iter().any(|(p, _)| p == prefix) {
            document
                .namespaces
                .push((prefix.to_owned(), uri.to_owned()));
        }
    }
    let texts = |name: &str| -> Vec<String> {
        document
            .array(name)
            .map(|a| {
                a.items
                    .iter()
                    .filter_map(|i| match i {
                        Item::Text { text, .. } => Some(text.clone()),
                        Item::Struct(_) => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut hierarchical = texts("lr:hierarchicalSubject");
    hierarchical.extend(tags.iter().cloned());
    hierarchical.sort();
    hierarchical.dedup();
    let mut subject = texts("dc:subject");
    subject.extend(
        hierarchical
            .iter()
            .flat_map(|t| t.split('|').map(str::to_owned)),
    );
    subject.sort();
    subject.dedup();
    let bag = |items: Vec<String>| Array {
        kind: ArrayKind::Bag,
        items: items
            .into_iter()
            .map(|text| Item::Text { lang: None, text })
            .collect(),
    };
    document.set_array("dc:subject", bag(subject));
    document.set_array("lr:hierarchicalSubject", bag(hierarchical));
}

/// The sidecar for a decision: the chosen style (looked up in `library`), the decided modules and
/// the exposure on darktable's import sidecar. If the style cannot be written safely (for example a
/// second module instance), the plain edit is built instead, the style is dropped from the
/// decision and a flag says why.
pub fn plan_sidecar(
    template: &str,
    decision: &mut Decision,
    library: &crate::StyleLibrary,
    taste: Option<&Taste>,
) -> Result<(String, StyleUse)> {
    let style = decision
        .style
        .chosen
        .as_deref()
        .and_then(|name| library.find(name))
        .map(|(_, s)| s);
    let modules = module_entries(decision, taste, style)?;
    match build_sidecar(template, decision, style, &modules) {
        Ok(built) => Ok(built),
        Err(error) if style.is_some() => {
            let name = decision.style.chosen.take().unwrap_or_default();
            decision
                .flags
                .push(format!("style {name} could not be applied: {error:#}"));
            let modules = module_entries(decision, taste, None)?;
            build_sidecar(template, decision, None, &modules)
        }
        Err(error) => Err(error),
    }
}
