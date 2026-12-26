//! Reading darktable's XMP sidecars (`photo.ARW.xmp`): the edit history of one photo.

use std::path::Path;

use anyhow::{Context, Result, bail};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use crate::history::{HistoryItem, final_state};

/// A drawn shape in the sidecar's mask history.
#[derive(Clone, Debug, PartialEq)]
pub struct MaskEntry {
    /// History position the shape belongs to.
    pub num: u32,
    pub id: i64,
    /// darktable's shape type flags (circle 1, path 2, group 4, gradient 8, ellipse 16, brush 32).
    pub kind: u32,
    pub name: String,
}

/// The darktable edit of one photo.
#[derive(Clone, Debug, PartialEq)]
pub struct Sidecar {
    pub xmp_version: u32,
    /// Every history entry, including those past `history_end`.
    pub history: Vec<HistoryItem>,
    /// Number of history entries in effect: darktable ignores the rest (they are steps the
    /// person undid but did not delete).
    pub history_end: usize,
    pub masks: Vec<MaskEntry>,
    /// darktable's pipeline order: (operation, instance) pairs.
    pub iop_order: Vec<(String, i32)>,
    pub auto_presets_applied: bool,
}

impl Sidecar {
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("reading darktable sidecar {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let mut reader = Reader::from_str(text);
        let mut sidecar = Sidecar {
            xmp_version: 0,
            history: Vec::new(),
            history_end: 0,
            masks: Vec::new(),
            iop_order: Vec::new(),
            auto_presets_applied: false,
        };
        let mut history_end: Option<usize> = None;
        let mut path: Vec<String> = Vec::new();
        let mut darktable_seen = false;
        loop {
            let (element, empty) = match reader.read_event().context("malformed XML")? {
                Event::Start(e) => (e.into_owned(), false),
                Event::Empty(e) => (e.into_owned(), true),
                Event::End(_) => {
                    path.pop();
                    continue;
                }
                Event::Eof => break,
                _ => continue,
            };
            let name = element.name().as_ref().to_owned();
            let attributes = attributes(&element)?;
            let get = |key: &str| {
                attributes
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, v)| v.as_str())
            };
            if name == "rdf:Description" {
                if let Some(v) = get("darktable:xmp_version") {
                    darktable_seen = true;
                    sidecar.xmp_version = v.parse().context("bad xmp_version")?;
                }
                if let Some(v) = get("darktable:history_end") {
                    history_end = Some(v.parse().context("bad history_end")?);
                }
                if let Some(v) = get("darktable:auto_presets_applied") {
                    sidecar.auto_presets_applied = v == "1";
                }
                if let Some(v) = get("darktable:iop_order_list") {
                    sidecar.iop_order = parse_iop_order(v)?;
                }
            }
            let in_list = |list: &str| path.iter().any(|p| p == list) && name == "rdf:li";
            if in_list("darktable:history") {
                if get("darktable:operation").is_none() {
                    bail!(
                        "history entry {} is not stored as attributes; this XMP layout (darktable \
                         before 3.0) is not supported",
                        sidecar.history.len()
                    );
                }
                sidecar.history.push(
                    history_item(&get, sidecar.history.len())
                        .with_context(|| format!("history entry {}", sidecar.history.len()))?,
                );
            } else if in_list("darktable:masks_history") {
                let number = |key: &str| -> Result<i64> {
                    get(key)
                        .with_context(|| format!("mask entry without `{key}`"))?
                        .parse()
                        .with_context(|| format!("bad `{key}`"))
                };
                sidecar.masks.push(MaskEntry {
                    num: number("darktable:mask_num")? as u32,
                    id: number("darktable:mask_id")?,
                    kind: number("darktable:mask_type")? as u32,
                    name: get("darktable:mask_name").unwrap_or("").to_owned(),
                });
            }
            if !empty {
                path.push(name);
            }
        }
        if !darktable_seen {
            bail!("not a darktable sidecar (no darktable:xmp_version)");
        }
        sidecar.history_end = history_end.unwrap_or(sidecar.history.len());
        if sidecar.history_end > sidecar.history.len() {
            bail!(
                "history_end {} is past the {} history entries",
                sidecar.history_end,
                sidecar.history.len()
            );
        }
        Ok(sidecar)
    }

    /// The entries in effect: the first `history_end`.
    pub fn active(&self) -> &[HistoryItem] {
        &self.history[..self.history_end]
    }

    /// The final state of each module instance, from the entries in effect, in darktable's
    /// pipeline order when the sidecar records it.
    pub fn modules(&self) -> Vec<HistoryItem> {
        let mut state = final_state(self.active());
        if !self.iop_order.is_empty() {
            let position = |item: &HistoryItem| {
                self.iop_order
                    .iter()
                    .position(|(op, instance)| {
                        *op == item.operation && *instance == item.multi_priority
                    })
                    .unwrap_or(usize::MAX)
            };
            state.sort_by_key(position);
        }
        state
    }

    /// Drawn shapes used by the entries in effect.
    pub fn active_masks(&self) -> Vec<&MaskEntry> {
        let mut latest: Vec<&MaskEntry> = Vec::new();
        let last_num = self
            .masks
            .iter()
            .filter(|m| (m.num as usize) < self.history_end)
            .map(|m| m.num)
            .max();
        if let Some(num) = last_num {
            latest.extend(self.masks.iter().filter(|m| m.num == num));
        }
        latest
    }
}

pub(crate) fn attributes(element: &BytesStart<'_>) -> Result<Vec<(String, String)>> {
    element
        .attributes()
        .map(|attribute| {
            let attribute = attribute.context("malformed attribute")?;
            Ok((
                attribute.key.as_ref().to_owned(),
                attribute
                    .normalized_value(XmlVersion::Explicit1_0)
                    .context("malformed attribute value")?
                    .into_owned(),
            ))
        })
        .collect()
}

fn parse_iop_order(text: &str) -> Result<Vec<(String, i32)>> {
    let parts: Vec<&str> = text.split(',').collect();
    if !parts.len().is_multiple_of(2) {
        bail!("iop_order_list has an odd number of entries");
    }
    parts
        .chunks(2)
        .map(|pair| {
            Ok((
                pair[0].to_owned(),
                pair[1]
                    .trim()
                    .parse()
                    .context("bad instance in iop_order_list")?,
            ))
        })
        .collect()
}

fn history_item<'a>(get: &impl Fn(&str) -> Option<&'a str>, index: usize) -> Result<HistoryItem> {
    let need = |key: &str| get(key).with_context(|| format!("missing `{key}`"));
    let number = |key: &str, default: i64| -> Result<i64> {
        get(key).map_or(Ok(default), |v| {
            v.trim()
                .parse()
                .with_context(|| format!("`{key}` is not a number"))
        })
    };
    HistoryItem::from_text(
        number("darktable:num", index as i64)? as u32,
        need("darktable:operation")?,
        number("darktable:enabled", 1)? != 0,
        number("darktable:modversion", 0)? as u32,
        need("darktable:params")?,
        number("darktable:blendop_version", 0)? as u32,
        get("darktable:blendop_params").unwrap_or(""),
        number("darktable:multi_priority", 0)? as i32,
        get("darktable:multi_name").unwrap_or(""),
    )
    .map(|item| HistoryItem {
        multi_name_hand_edited: get("darktable:multi_name_hand_edited") == Some("1"),
        ..item
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDECAR: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:darktable="http://darktable.sf.net/"
  darktable:xmp_version="5" darktable:auto_presets_applied="1" darktable:history_end="2"
  darktable:iop_order_list="exposure,0,colisa,0,exposure,1">
 <darktable:masks_history><rdf:Seq>
  <rdf:li darktable:mask_num="1" darktable:mask_id="7" darktable:mask_type="2" darktable:mask_name="path #1" darktable:mask_version="6" darktable:mask_points="00" darktable:mask_nb="1" darktable:mask_src="00"/>
 </rdf:Seq></darktable:masks_history>
 <darktable:history><rdf:Seq>
  <rdf:li darktable:num="0" darktable:operation="colisa" darktable:enabled="1" darktable:modversion="1" darktable:params="285c0f3e0000000000000000" darktable:multi_name="" darktable:multi_priority="0" darktable:blendop_version="7" darktable:blendop_params="gz12eJxjYGBgkGAAgRNODESDBnsIHll8ANNSGQM="/>
  <rdf:li darktable:num="1" darktable:operation="exposure" darktable:enabled="1" darktable:modversion="6" darktable:params="00000000000000003333333f00004842000080c001000000" darktable:multi_name="a &amp; b" darktable:multi_priority="1"/>
  <rdf:li darktable:num="2" darktable:operation="colisa" darktable:enabled="0" darktable:modversion="1" darktable:params="000000000000000000000000" darktable:multi_name="" darktable:multi_priority="0"/>
 </rdf:Seq></darktable:history>
</rdf:Description></rdf:RDF></x:xmpmeta>"#;

    #[test]
    fn a_sidecar_parses_and_history_end_hides_later_steps() {
        let sidecar = Sidecar::parse(SIDECAR).unwrap();
        assert_eq!((sidecar.xmp_version, sidecar.history.len()), (5, 3));
        assert_eq!(sidecar.history_end, 2);
        assert_eq!(sidecar.history[1].multi_name, "a & b");
        let modules = sidecar.modules();
        // The colisa entry past history_end (disabled) is ignored: the first one stays.
        assert_eq!(modules.len(), 2);
        assert_eq!(modules[0].operation, "colisa");
        assert!(modules[0].enabled);
        assert_eq!(modules[1].label(), "exposure (a & b)");
        assert_eq!(sidecar.active_masks().len(), 1);
        assert_eq!(sidecar.iop_order[2], ("exposure".to_owned(), 1));
    }

    #[test]
    fn non_darktable_xmp_is_refused() {
        assert!(Sidecar::parse(r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"/>"#).is_err());
    }
}
