//! Reading darktable `.dtstyle` files.

use std::path::Path;

use anyhow::{Context, Result, bail};
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::history::HistoryItem;

/// A darktable style: a named list of module settings to apply on top of an edit.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub name: String,
    pub description: String,
    /// The style's own module order (`<iop_list>`), as darktable's text, if it has one.
    pub iop_list: Option<String>,
    pub items: Vec<HistoryItem>,
}

impl Style {
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("reading style {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let mut reader = Reader::from_str(text);
        let mut path: Vec<String> = Vec::new();
        let mut value = String::new();
        let mut style = Style {
            name: String::new(),
            description: String::new(),
            iop_list: None,
            items: Vec::new(),
        };
        let mut plugin: Option<Vec<(String, String)>> = None;
        let mut root_seen = false;
        loop {
            match reader.read_event().context("malformed XML")? {
                Event::Start(e) => {
                    let name = e.name().as_ref().to_owned();
                    if path.is_empty() {
                        if name != "darktable_style" {
                            bail!("not a darktable style (root element `{name}`)");
                        }
                        root_seen = true;
                    }
                    if name == "plugin" {
                        plugin = Some(Vec::new());
                    }
                    path.push(name);
                    value.clear();
                }
                Event::Empty(e) => {
                    // An empty element is an empty value, such as `<multi_name/>`.
                    let name = e.name().as_ref().to_owned();
                    if let Some(fields) = plugin.as_mut() {
                        fields.push((name, String::new()));
                    }
                }
                Event::Text(e) => value.push_str(&e.xml10_content()),
                Event::CData(e) => value.push_str(&e.into_inner()),
                Event::GeneralRef(e) => value.push(resolve_entity(&e)?),
                Event::End(_) => {
                    let name = path.pop().unwrap_or_default();
                    let parent = path.last().map(String::as_str);
                    match (parent, name.as_str()) {
                        (Some("info"), "name") => style.name = value.clone(),
                        (Some("info"), "description") => style.description = value.clone(),
                        (Some("info"), "iop_list") => style.iop_list = Some(value.clone()),
                        (Some("plugin"), field) => {
                            if let Some(fields) = plugin.as_mut() {
                                fields.push((field.to_owned(), value.clone()));
                            }
                        }
                        (Some("style"), "plugin") => {
                            let fields = plugin.take().unwrap_or_default();
                            style.items.push(item_from_fields(&fields).with_context(|| {
                                format!("plugin {} of the style", style.items.len() + 1)
                            })?);
                        }
                        _ => {}
                    }
                    value.clear();
                }
                Event::Eof => break,
                _ => {}
            }
        }
        if !root_seen {
            bail!("not a darktable style (no `darktable_style` element)");
        }
        Ok(style)
    }
}

impl Style {
    /// The style as darktable 5.6.2 writes a `.dtstyle` file (`dt_styles_save_to_file`,
    /// src/common/styles.c): one line after the XML declaration, blobs encoded as in sidecars.
    pub fn to_dtstyle(&self) -> String {
        let mut x = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        x.push_str("<darktable_style version=\"1.0\"><info>");
        element(&mut x, "name", &self.name);
        element(&mut x, "description", &self.description);
        if let Some(order) = &self.iop_list {
            element(&mut x, "iop_list", order);
        }
        x.push_str("</info><style>");
        for item in &self.items {
            x.push_str("<plugin>");
            element(&mut x, "num", &item.num.to_string());
            element(&mut x, "module", &item.version.to_string());
            element(&mut x, "operation", &item.operation);
            element(&mut x, "op_params", &crate::encode_blob(&item.params));
            element(&mut x, "enabled", if item.enabled { "1" } else { "0" });
            element(
                &mut x,
                "blendop_params",
                &crate::encode_blob(&item.blend_params),
            );
            element(&mut x, "blendop_version", &item.blend_version.to_string());
            element(&mut x, "multi_priority", &item.multi_priority.to_string());
            element(&mut x, "multi_name", &item.multi_name);
            element(
                &mut x,
                "multi_name_hand_edited",
                if item.multi_name_hand_edited {
                    "1"
                } else {
                    "0"
                },
            );
            x.push_str("</plugin>");
        }
        x.push_str("</style></darktable_style>\n");
        x
    }
}

/// An element as libxml2's text writer writes it: `& < >` and carriage returns escaped.
fn element(x: &mut String, name: &str, text: &str) {
    x.push('<');
    x.push_str(name);
    x.push('>');
    for c in text.chars() {
        match c {
            '&' => x.push_str("&amp;"),
            '<' => x.push_str("&lt;"),
            '>' => x.push_str("&gt;"),
            '\r' => x.push_str("&#13;"),
            c => x.push(c),
        }
    }
    x.push_str("</");
    x.push_str(name);
    x.push('>');
}

pub(crate) fn resolve_entity(e: &quick_xml::events::BytesRef<'_>) -> Result<char> {
    if let Some(c) = e.resolve_char_ref().context("bad character reference")? {
        return Ok(c);
    }
    Ok(match e.as_ref() {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        other => bail!("unknown entity `&{};`", other),
    })
}

fn item_from_fields(fields: &[(String, String)]) -> Result<HistoryItem> {
    let get = |name: &str| {
        fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    };
    let need = |name: &str| get(name).with_context(|| format!("missing `{name}`"));
    let number = |name: &str| -> Result<i64> {
        need(name)?
            .trim()
            .parse()
            .with_context(|| format!("`{name}` is not a number"))
    };
    HistoryItem::from_text(
        number("num")? as u32,
        need("operation")?,
        number("enabled")? != 0,
        number("module")? as u32,
        need("op_params")?,
        get("blendop_version")
            .map(|v| v.trim().parse())
            .transpose()?
            .unwrap_or(0),
        get("blendop_params").unwrap_or(""),
        get("multi_priority")
            .map(|v| v.trim().parse())
            .transpose()?
            .unwrap_or(0),
        get("multi_name").unwrap_or(""),
    )
    .map(|item| HistoryItem {
        multi_name_hand_edited: get("multi_name_hand_edited").map(str::trim) == Some("1"),
        ..item
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACROS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<darktable_style version="1.0"><info><name>acros &amp; green</name><description></description></info><style><plugin><num>2</num><module>2</module><operation>monochrome</operation><op_params>db7094c244679c420000004000000000</op_params><enabled>1</enabled><blendop_params>gz12eJxjYGBgkGAAgRNODESDBnsIHll8ANNSGQM=</blendop_params><blendop_version>7</blendop_version><multi_priority>0</multi_priority><multi_name></multi_name><multi_name_hand_edited>0</multi_name_hand_edited></plugin><plugin><num>4</num><module>1</module><operation>colisa</operation><op_params>285c0f3e0000000000000000</op_params><enabled>0</enabled><blendop_params>gz12eJxjYGBgkGAAgRNODESDBnsIHll8ANNSGQM=</blendop_params><blendop_version>7</blendop_version><multi_priority>1</multi_priority><multi_name>x</multi_name><multi_name_hand_edited>0</multi_name_hand_edited></plugin></style></darktable_style>"#;

    #[test]
    fn a_style_parses_into_its_plugins() {
        let style = Style::parse(ACROS).unwrap();
        assert_eq!(style.name, "acros & green");
        assert_eq!(style.items.len(), 2);
        let mono = &style.items[0];
        assert_eq!(
            (mono.operation.as_str(), mono.version, mono.num),
            ("monochrome", 2, 2)
        );
        assert!(mono.enabled);
        assert_eq!(mono.params.len(), 16);
        let colisa = &style.items[1];
        assert!(!colisa.enabled);
        assert_eq!(
            (colisa.multi_priority, colisa.multi_name.as_str()),
            (1, "x")
        );
        let fields = colisa.decode().unwrap();
        assert!((fields.number("contrast").unwrap() - 0.14).abs() < 1e-6);
    }

    #[test]
    fn other_xml_is_refused() {
        assert!(Style::parse("<x:xmpmeta></x:xmpmeta>").is_err());
        assert!(Style::parse("not xml <").is_err());
    }
}
