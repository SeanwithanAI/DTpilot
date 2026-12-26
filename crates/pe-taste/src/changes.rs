//! What the owner changed after dtpilot: the module state of dtpilot's sidecar against the one
//! darktable wrote next to the RAW after the owner's fine-tuning. Compared module instance by
//! module instance (operation and instance number), on what darktable processes: on/off, the
//! parameters and the blending. The order of history entries, their names and history compression
//! do not count.

use std::collections::BTreeMap;

use anyhow::Result;
use pe_darktable::{HistoryItem, Sidecar, Value};
use serde::{Deserialize, Serialize};

/// One module instance the owner changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub operation: String,
    pub instance: i32,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum What {
    /// Not in dtpilot's sidecar (or off there) and on in the owner's.
    Added,
    /// On in dtpilot's sidecar, off or gone in the owner's.
    Removed,
    /// Settings changed: the numeric settings that differ (name, dtpilot's, the owner's); empty
    /// when only text or the blending changed.
    Settings(Vec<(String, f64, f64)>),
}

impl Change {
    pub fn describe(&self) -> String {
        let name = if self.instance == 0 {
            self.operation.clone()
        } else {
            format!("{} {}", self.operation, self.instance)
        };
        match &self.what {
            What::Added => format!("{name} added"),
            What::Removed => format!("{name} turned off"),
            What::Settings(fields) if fields.is_empty() => {
                format!("{name}: blending or text changed")
            }
            What::Settings(fields) => {
                let shown: Vec<String> = fields
                    .iter()
                    .take(6)
                    .map(|(n, a, b)| format!("{n} {} → {}", short(*a), short(*b)))
                    .collect();
                let more = fields.len().saturating_sub(6);
                format!(
                    "{name}: {}{}",
                    shown.join(", "),
                    if more > 0 {
                        format!(" and {more} more")
                    } else {
                        String::new()
                    }
                )
            }
        }
    }
}

fn short(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".to_owned()
    } else {
        s.to_owned()
    }
}

type Key = (String, i32);

fn state(text: &str) -> Result<BTreeMap<Key, HistoryItem>> {
    Ok(Sidecar::parse(text)?
        .modules()
        .into_iter()
        .map(|m| ((m.operation.clone(), m.multi_priority), m))
        .collect())
}

/// The numeric settings (array elements numbered) of a module's parameters.
fn numbers(item: &HistoryItem) -> Option<BTreeMap<String, f64>> {
    let fields = item.decode().ok()?;
    let mut out = BTreeMap::new();
    for (name, value) in &fields.0 {
        flatten(name, value, &mut out);
    }
    Some(out)
}

fn flatten(name: &str, value: &Value, out: &mut BTreeMap<String, f64>) {
    match value {
        Value::Float(f) => {
            out.insert(name.to_owned(), *f as f64);
        }
        Value::Int(i) => {
            out.insert(name.to_owned(), *i as f64);
        }
        Value::UInt(u) => {
            out.insert(name.to_owned(), *u as f64);
        }
        Value::U16(u) => {
            out.insert(name.to_owned(), *u as f64);
        }
        Value::List(items) => {
            for (i, v) in items.iter().enumerate() {
                flatten(&format!("{name}[{i}]"), v, out);
            }
        }
        Value::Struct(fields) => {
            for (n, v) in &fields.0 {
                flatten(&format!("{name}.{n}"), v, out);
            }
        }
        Value::Text(_) => {}
    }
}

/// The module instances the owner changed, in operation order; empty when the photo is as dtpilot
/// left it.
pub fn changes(dtpilot: &str, owner: &str) -> Result<Vec<Change>> {
    let (before, after) = (state(dtpilot)?, state(owner)?);
    let mut out = Vec::new();
    let keys: std::collections::BTreeSet<&Key> = before.keys().chain(after.keys()).collect();
    for key in keys {
        let (b, a) = (
            before.get(key).filter(|m| m.enabled),
            after.get(key).filter(|m| m.enabled),
        );
        let what = match (b, a) {
            (None, None) => continue,
            (None, Some(_)) => What::Added,
            (Some(_), None) => What::Removed,
            (Some(b), Some(a)) => {
                if b.params == a.params
                    && b.blend_params == a.blend_params
                    && b.blend_version == a.blend_version
                    && b.version == a.version
                {
                    continue;
                }
                let fields = match (numbers(b), numbers(a)) {
                    (Some(nb), Some(na)) if b.version == a.version => nb
                        .iter()
                        .filter_map(|(n, vb)| {
                            let va = *na.get(n)?;
                            ((vb - va).abs() > 1e-6).then(|| (n.clone(), *vb, va))
                        })
                        .collect(),
                    _ => vec![],
                };
                What::Settings(fields)
            }
        };
        out.push(Change {
            operation: key.0.clone(),
            instance: key.1,
            what,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(name: &str) -> Option<String> {
        let path = pe_testkit::reference_file(&format!("edited-examples/{name}.ARW.xmp"))?;
        Some(std::fs::read_to_string(path).unwrap())
    }

    #[test]
    fn the_same_sidecar_has_no_changes_and_a_new_entry_is_found() {
        let Some(text) = example("photo-23") else {
            return;
        };
        assert!(changes(&text, &text).unwrap().is_empty());
        // One more entry: exposure set to +2 EV.
        let sidecar = Sidecar::parse(&text).unwrap();
        let exposure = sidecar
            .modules()
            .into_iter()
            .find(|m| m.operation == "exposure" && m.multi_priority == 0)
            .unwrap();
        let mut fields = exposure.decode().unwrap();
        let before = fields.number("exposure").unwrap();
        fields
            .0
            .iter_mut()
            .find(|(n, _)| n == "exposure")
            .unwrap()
            .1 = Value::Float(2.0);
        let changed = HistoryItem {
            params: pe_darktable::layouts()
                .encode_params_onto(
                    "exposure",
                    exposure.version,
                    Some(&exposure.params),
                    &fields,
                )
                .unwrap(),
            ..exposure.clone()
        };
        let mut document = pe_darktable::xmpdoc::Document::parse(&text).unwrap();
        pe_darktable::write::append_history(&mut document, &[changed]).unwrap();
        let found = changes(&text, &document.to_xml()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].what,
            What::Settings(vec![("exposure".into(), before, 2.0)])
        );
        assert!(
            found[0].describe().starts_with("exposure: exposure "),
            "{}",
            found[0].describe()
        );
        // Turned off by the owner.
        let off = HistoryItem {
            enabled: false,
            ..exposure
        };
        let mut document = pe_darktable::xmpdoc::Document::parse(&text).unwrap();
        pe_darktable::write::append_history(&mut document, &[off]).unwrap();
        let found = changes(&text, &document.to_xml()).unwrap();
        assert_eq!(found[0].what, What::Removed);
        assert_eq!(found[0].describe(), "exposure turned off");
        // Seen the other way round: added.
        let found = changes(&document.to_xml(), &text).unwrap();
        assert_eq!(found[0].what, What::Added);
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!(short(0.5), "0.5");
        assert_eq!(short(-0.0001), "0");
        assert_eq!(short(2.0), "2");
        assert_eq!(short(-1.23456), "-1.235");
    }
}
