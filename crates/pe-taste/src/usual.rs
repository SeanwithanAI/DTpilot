//! A module as the owner usually sets it: for each setting the median of their values (decimal
//! settings) or the most common one (whole numbers: modes, flags), over their edits, with a
//! leave-one-out check of how far "the usual" lands from what they chose.

use anyhow::{Context, Result, bail};
use pe_darktable::{HistoryItem, Value, layouts};
use serde::{Deserialize, Serialize};

/// Modules whose usual settings dtpilot repeats.
pub const USUAL_MODULES: [&str; 2] = ["colorbalancergb", "toneequal"];

/// One setting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsualField {
    pub name: String,
    pub value: f64,
    /// A whole number (a mode or flag): the most common value is used, not the median.
    pub whole: bool,
    /// Median absolute deviation of the owner's values.
    pub spread: f64,
    /// Mean distance between each of the owner's values and the usual value of the others.
    pub check_error: f64,
}

/// A module's usual settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsualModule {
    pub operation: String,
    pub version: u32,
    /// Edited photos with the module on (first instance, not masked, this version).
    pub photos: usize,
    /// The entry the usual values are written onto: the owner's instance on the first of those
    /// photos, for its blending and for settings that are not numbers.
    pub base_params: Vec<u8>,
    pub blend_version: u32,
    pub blend_params: Vec<u8>,
    pub fields: Vec<UsualField>,
}

impl UsualModule {
    /// Learns from the owner's entries of one module (final state, enabled, unmasked, first
    /// instance). Uses the most common version only. `None` without entries.
    pub fn learn(operation: &str, entries: &[&HistoryItem]) -> Result<Option<Self>> {
        let mut versions: Vec<(u32, usize)> = Vec::new();
        for e in entries.iter().filter(|e| e.operation == operation) {
            match versions.iter_mut().find(|(v, _)| *v == e.version) {
                Some((_, n)) => *n += 1,
                None => versions.push((e.version, 1)),
            }
        }
        let Some(&(version, _)) = versions.iter().max_by_key(|(v, n)| (*n, *v)) else {
            return Ok(None);
        };
        let used: Vec<&HistoryItem> = entries
            .iter()
            .copied()
            .filter(|e| e.operation == operation && e.version == version)
            .collect();
        let decoded = used
            .iter()
            .map(|e| e.decode())
            .collect::<Result<Vec<_>>>()?;
        let mut fields = Vec::new();
        for (name, value) in &decoded[0].0 {
            let whole = match value {
                Value::Float(_) => false,
                Value::Int(_) | Value::UInt(_) | Value::U16(_) => true,
                _ => continue,
            };
            let values: Vec<f64> = decoded
                .iter()
                .map(|f| f.number(name))
                .collect::<Result<_>>()?;
            let usual = |list: &[f64]| if whole { mode(list) } else { median(list) };
            let value = usual(&values);
            let check_error = if values.len() >= 2 {
                (0..values.len())
                    .map(|i| {
                        let others: Vec<f64> = values
                            .iter()
                            .enumerate()
                            .filter(|(j, _)| *j != i)
                            .map(|(_, v)| *v)
                            .collect();
                        (values[i] - usual(&others)).abs()
                    })
                    .sum::<f64>()
                    / values.len() as f64
            } else {
                0.0
            };
            let deviations: Vec<f64> = values.iter().map(|v| (v - value).abs()).collect();
            fields.push(UsualField {
                name: name.clone(),
                value,
                whole,
                spread: median(&deviations),
                check_error,
            });
        }
        let base = used[0];
        Ok(Some(Self {
            operation: operation.to_owned(),
            version,
            photos: used.len(),
            base_params: base.params.clone(),
            blend_version: base.blend_version,
            blend_params: base.blend_params.clone(),
            fields,
        }))
    }

    /// The usual value of a setting.
    pub fn value(&self, name: &str) -> Option<f64> {
        self.fields.iter().find(|f| f.name == name).map(|f| f.value)
    }

    /// A history entry with the usual settings, `overrides` replacing some of them.
    pub fn entry(&self, overrides: &[(&str, f64)]) -> Result<HistoryItem> {
        let base = HistoryItem {
            num: 0,
            operation: self.operation.clone(),
            enabled: true,
            version: self.version,
            params: self.base_params.clone(),
            blend_version: self.blend_version,
            blend_params: self.blend_params.clone(),
            multi_priority: 0,
            multi_name: String::new(),
            multi_name_hand_edited: false,
        };
        let mut fields = base.decode()?;
        for (name, slot) in fields.0.iter_mut() {
            let value = match overrides.iter().find(|(n, _)| n == name) {
                Some((_, v)) => *v,
                None => match self.value(name) {
                    Some(v) => v,
                    None => continue,
                },
            };
            *slot = match slot {
                Value::Float(_) => Value::Float(value as f32),
                Value::Int(_) => Value::Int(value.round() as i32),
                Value::UInt(_) => Value::UInt(value.round().max(0.0) as u32),
                Value::U16(_) => Value::U16(value.round().clamp(0.0, 65535.0) as u16),
                other => bail!("{} `{name}` is not a number: {other:?}", self.operation),
            };
        }
        for (name, _) in overrides {
            fields
                .0
                .iter()
                .find(|(n, _)| n == name)
                .with_context(|| format!("{} has no `{name}`", self.operation))?;
        }
        let params = layouts().encode_params_onto(
            &self.operation,
            self.version,
            Some(&self.base_params),
            &fields,
        )?;
        Ok(HistoryItem { params, ..base })
    }
}

pub(crate) fn median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    }
}

/// The most common value; ties go to the smaller.
fn mode(values: &[f64]) -> f64 {
    let mut counts: Vec<(f64, usize)> = Vec::new();
    for v in values {
        match counts.iter_mut().find(|(x, _)| x == v) {
            Some((_, n)) => *n += 1,
            None => counts.push((*v, 1)),
        }
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.total_cmp(&a.0)))
        .map_or(0.0, |(v, _)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medians_modes_and_the_check() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), 2.5);
        assert_eq!(mode(&[4.0, 1.0, 4.0, 1.0, 2.0]), 1.0);
        assert_eq!(mode(&[4.0, 4.0, 1.0]), 4.0);
    }

    #[test]
    fn one_entry_comes_back_byte_for_byte_and_overrides_land() {
        let Some(path) = pe_testkit::reference_file("edited-examples/photo-65.ARW.xmp") else {
            return;
        };
        let edit = crate::PastEdit::load(&path).unwrap();
        let original = edit
            .usual_entries
            .iter()
            .find(|e| e.operation == "toneequal")
            .unwrap();
        let usual = UsualModule::learn("toneequal", &[original])
            .unwrap()
            .unwrap();
        assert_eq!(usual.photos, 1);
        assert!(usual.fields.iter().all(|f| f.check_error == 0.0));
        let entry = usual.entry(&[]).unwrap();
        assert_eq!(entry.params, original.params);
        assert_eq!(entry.blend_params, original.blend_params);
        let changed = usual.entry(&[("exposure_boost", -1.25)]).unwrap();
        assert_eq!(
            changed.decode().unwrap().number("exposure_boost").unwrap(),
            -1.25
        );
        assert!(usual.entry(&[("no_such_setting", 1.0)]).is_err());
        // Another module's entries are not mixed in.
        assert!(
            UsualModule::learn("colorbalancergb", &[original])
                .unwrap()
                .is_none()
        );
    }
}
