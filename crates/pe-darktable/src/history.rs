//! darktable history: the module entries of a style or of an edit's XMP sidecar.

use anyhow::{Context, Result};

use crate::layout::{Fields, decode_blob, layouts};

/// One history entry: a module instance with its settings at that point.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryItem {
    /// Position in the history (styles: the plugin's `num`).
    pub num: u32,
    /// darktable's operation name, for example `exposure`.
    pub operation: String,
    pub enabled: bool,
    /// Version of the module's parameter layout.
    pub version: u32,
    pub params: Vec<u8>,
    pub blend_version: u32,
    pub blend_params: Vec<u8>,
    /// Instance number when a module is used more than once (0 for the first).
    pub multi_priority: i32,
    /// Instance name shown in darktable, often empty.
    pub multi_name: String,
    /// Whether the person typed the instance name (darktable then keeps it as is).
    pub multi_name_hand_edited: bool,
}

impl HistoryItem {
    /// Builds an entry from the parameter strings as they appear in the file.
    #[allow(clippy::too_many_arguments)]
    pub fn from_text(
        num: u32,
        operation: &str,
        enabled: bool,
        version: u32,
        params: &str,
        blend_version: u32,
        blend_params: &str,
        multi_priority: i32,
        multi_name: &str,
    ) -> Result<Self> {
        Ok(Self {
            num,
            operation: operation.to_owned(),
            enabled,
            version,
            params: decode_blob(params)
                .with_context(|| format!("{operation}: module parameters"))?,
            blend_version,
            blend_params: decode_blob(blend_params)
                .with_context(|| format!("{operation}: blend parameters"))?,
            multi_priority,
            multi_name: multi_name.to_owned(),
            multi_name_hand_edited: false,
        })
    }

    /// The module's settings as named fields.
    pub fn decode(&self) -> Result<Fields> {
        layouts().decode_params(&self.operation, self.version, &self.params)
    }

    /// The blending settings (opacity, blend mode, masks) as named fields. darktable sometimes
    /// stores none for modules that cannot blend.
    pub fn decode_blend(&self) -> Result<Option<Fields>> {
        if self.blend_params.is_empty() {
            return Ok(None);
        }
        layouts()
            .decode_blend(self.blend_version, &self.blend_params)
            .map(Some)
    }

    /// What the blending does to this module's result, in terms the importer can act on.
    pub fn blending(&self) -> Result<Blending> {
        let Some(fields) = self.decode_blend()? else {
            return Ok(Blending::default());
        };
        let opacity = fields.number("opacity").unwrap_or(100.0);
        // Version 1 has a single `mode` (0 is off); later versions have `mask_mode` with flags:
        // 1 enabled, 2 drawn mask, 4 parametric (conditional) mask, 8 raster mask.
        let (mask_mode, blend_mode) = if self.blend_version.max(1) == 1 {
            let mode = fields.number("mode")? as u32;
            (u32::from(mode != 0), mode)
        } else {
            (
                fields.number("mask_mode")? as u32,
                fields.number("blend_mode")? as u32,
            )
        };
        let enabled = mask_mode & 1 != 0;
        Ok(Blending {
            opacity: if enabled { opacity } else { 100.0 },
            drawn_mask: enabled && mask_mode & 2 != 0,
            parametric_mask: enabled && mask_mode & 4 != 0,
            raster_mask: enabled && mask_mode & 8 != 0,
            blend_mode: if enabled { blend_mode } else { 0 },
        })
    }

    /// A label for messages: the operation, with its instance name or number if it has one.
    pub fn label(&self) -> String {
        match (self.multi_name.trim(), self.multi_priority) {
            ("", 0) => self.operation.clone(),
            ("", n) => format!("{} {}", self.operation, n),
            (name, _) => format!("{} ({name})", self.operation),
        }
    }
}

/// How a module's result is blended into the image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blending {
    /// 0 to 100.
    pub opacity: f64,
    pub drawn_mask: bool,
    pub parametric_mask: bool,
    pub raster_mask: bool,
    /// darktable's blend mode number; 0 is "normal" when blending is off.
    pub blend_mode: u32,
}

impl Default for Blending {
    fn default() -> Self {
        Self {
            opacity: 100.0,
            drawn_mask: false,
            parametric_mask: false,
            raster_mask: false,
            blend_mode: 0,
        }
    }
}

impl Blending {
    /// Whether the module acts on only part of the picture.
    pub fn is_local(&self) -> bool {
        self.drawn_mask || self.parametric_mask || self.raster_mask
    }
}

/// The state of every module instance after replaying `items` in order: for each instance the
/// last entry wins. The result keeps the order in which instances first appeared.
pub fn final_state(items: &[HistoryItem]) -> Vec<HistoryItem> {
    let mut out: Vec<HistoryItem> = Vec::new();
    for item in items {
        match out
            .iter_mut()
            .find(|s| s.operation == item.operation && s.multi_priority == item.multi_priority)
        {
            Some(slot) => *slot = item.clone(),
            None => out.push(item.clone()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(num: u32, operation: &str, priority: i32, params: &str) -> HistoryItem {
        HistoryItem::from_text(num, operation, true, 1, params, 0, "", priority, "").unwrap()
    }

    #[test]
    fn the_last_entry_of_each_instance_wins() {
        let items = [
            item(0, "exposure", 0, "01"),
            item(1, "tonecurve", 0, "02"),
            item(2, "exposure", 1, "03"),
            item(3, "exposure", 0, "04"),
        ];
        let state = final_state(&items);
        let summary: Vec<_> = state
            .iter()
            .map(|s| (s.operation.as_str(), s.multi_priority, s.params[0]))
            .collect();
        assert_eq!(
            summary,
            [("exposure", 0, 4), ("tonecurve", 0, 2), ("exposure", 1, 3)]
        );
        assert_eq!(state[2].label(), "exposure 1");
    }

    #[test]
    fn blending_flags_are_read_from_the_blend_parameters() {
        // Blend version 1, mode 0 (off), opacity 100: no blending.
        let off = HistoryItem::from_text(
            0,
            "colorcontrast",
            true,
            1,
            "00",
            0,
            "000000000000c84200000000",
            0,
            "",
        )
        .unwrap();
        assert_eq!(off.blending().unwrap(), Blending::default());
        // Version 7 default parameters: blending off.
        let default7 = HistoryItem::from_text(
            0,
            "monochrome",
            true,
            2,
            "00",
            7,
            "gz12eJxjYGBgkGAAgRNODESDBnsIHll8ANNSGQM=",
            0,
            "",
        )
        .unwrap();
        assert!(!default7.blending().unwrap().is_local());
    }
}
