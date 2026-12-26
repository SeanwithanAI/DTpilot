//! An XMP sidecar as a document: every property in order, read and written in the exact layout darktable
//! writes through exiv2, so that reading a darktable sidecar and writing it back gives the same bytes.
//!
//! The layout (exiv2's compact RDF, as darktable 5.6.2 writes it): simple properties are attributes of
//! the single `rdf:Description`, one per line; arrays (`rdf:Seq`, `rdf:Bag`, `rdf:Alt`) are child
//! elements whose items are either text or a struct of simple fields written as attributes of a
//! self-closing `rdf:li`. Anything deeper is refused rather than lost.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::xmp::attributes;

const RDF_URI: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const META_URI: &str = "adobe:ns:meta/";

/// The kind of an XMP array.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrayKind {
    Seq,
    Bag,
    Alt,
}

impl ArrayKind {
    fn tag(self) -> &'static str {
        match self {
            Self::Seq => "rdf:Seq",
            Self::Bag => "rdf:Bag",
            Self::Alt => "rdf:Alt",
        }
    }

    fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "rdf:Seq" => Some(Self::Seq),
            "rdf:Bag" => Some(Self::Bag),
            "rdf:Alt" => Some(Self::Alt),
            _ => None,
        }
    }
}

/// One array item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// `<rdf:li>text</rdf:li>`, or with `xml:lang` in a language alternative.
    Text { lang: Option<String>, text: String },
    /// `<rdf:li a="…" b="…"/>`: a struct of simple fields, in order.
    Struct(Vec<(String, String)>),
}

/// An array property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Array {
    pub kind: ArrayKind,
    pub items: Vec<Item>,
}

/// A whole XMP sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    /// `x:xmptk`, e.g. "XMP Core 4.4.0-Exiv2".
    pub toolkit: String,
    /// Namespace declarations on `rdf:Description`, in order: (prefix, URI).
    pub namespaces: Vec<(String, String)>,
    pub about: String,
    /// Simple properties, in order: (qualified name, value).
    pub properties: Vec<(String, String)>,
    /// Array properties, in order: (qualified name, array).
    pub arrays: Vec<(String, Array)>,
}

impl Document {
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("reading XMP {}", path.display()))
    }

    /// The value of a simple property.
    pub fn property(&self, name: &str) -> Option<&str> {
        self.properties
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// Sets a simple property, keeping its place if it exists, else adding it at the end.
    pub fn set_property(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        match self.properties.iter_mut().find(|(n, _)| n == name) {
            Some((_, v)) => *v = value,
            None => self.properties.push((name.to_owned(), value)),
        }
    }

    /// Sets a simple property, keeping its place if it exists, else adding it right after `after`
    /// (or at the end if `after` is missing).
    pub fn set_property_after(&mut self, name: &str, value: impl Into<String>, after: &str) {
        let value = value.into();
        if let Some((_, v)) = self.properties.iter_mut().find(|(n, _)| n == name) {
            *v = value;
            return;
        }
        match self.properties.iter().position(|(n, _)| n == after) {
            Some(i) => self.properties.insert(i + 1, (name.to_owned(), value)),
            None => self.properties.push((name.to_owned(), value)),
        }
    }

    /// Removes a simple property if present.
    pub fn remove_property(&mut self, name: &str) {
        self.properties.retain(|(n, _)| n != name);
    }

    /// An array property.
    pub fn array(&self, name: &str) -> Option<&Array> {
        self.arrays.iter().find(|(n, _)| n == name).map(|(_, a)| a)
    }

    /// Replaces an array property, keeping its place if it exists, else adding it at the end.
    pub fn set_array(&mut self, name: &str, array: Array) {
        match self.arrays.iter_mut().find(|(n, _)| n == name) {
            Some((_, a)) => *a = array,
            None => self.arrays.push((name.to_owned(), array)),
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        let mut reader = Reader::from_str(text);
        let mut doc = Document {
            toolkit: String::new(),
            namespaces: Vec::new(),
            about: String::new(),
            properties: Vec::new(),
            arrays: Vec::new(),
        };
        let mut seen_description = false;
        // Where we are: the property element, its array, and an open text item.
        let mut property: Option<String> = None;
        let mut array: Option<Array> = None;
        let mut text_item: Option<(Option<String>, String)> = None;
        loop {
            let event = reader.read_event().context("malformed XML")?;
            let (element, empty) = match event {
                Event::Start(e) => (e.into_owned(), false),
                Event::Empty(e) => (e.into_owned(), true),
                Event::Text(t) => {
                    let content = t.xml10_content();
                    if let Some((_, text)) = text_item.as_mut() {
                        text.push_str(&content);
                    } else {
                        ensure!(
                            content.trim().is_empty(),
                            "unexpected text `{}`",
                            content.trim()
                        );
                    }
                    continue;
                }
                Event::GeneralRef(r) => {
                    let Some((_, text)) = text_item.as_mut() else {
                        bail!("unexpected entity reference");
                    };
                    let resolved = match r.resolve_char_ref().context("bad character reference")? {
                        Some(c) => c,
                        None => match &*r {
                            "amp" => '&',
                            "lt" => '<',
                            "gt" => '>',
                            "quot" => '"',
                            "apos" => '\'',
                            other => bail!("unknown entity &{other};"),
                        },
                    };
                    text.push(resolved);
                    continue;
                }
                Event::End(e) => {
                    let name = e.name().as_ref().to_owned();
                    if name == "rdf:li" {
                        if let Some((lang, text)) = text_item.take() {
                            array
                                .as_mut()
                                .context("an item outside an array")?
                                .items
                                .push(Item::Text { lang, text });
                        }
                    } else if ArrayKind::from_tag(&name).is_some() {
                        // The array stays open until its property element ends.
                    } else if property.as_deref() == Some(name.as_str()) {
                        let array = array
                            .take()
                            .with_context(|| format!("{name} has no array"))?;
                        doc.arrays.push((name, array));
                        property = None;
                    }
                    continue;
                }
                Event::Decl(_) | Event::Eof => {
                    if matches!(event, Event::Eof) {
                        break;
                    }
                    continue;
                }
                Event::Comment(_) | Event::PI(_) | Event::DocType(_) | Event::CData(_) => {
                    bail!("unexpected comment, instruction or CDATA in a darktable sidecar")
                }
            };
            let name = element.name().as_ref().to_owned();
            let attrs = attributes(&element)?;
            match name.as_str() {
                "x:xmpmeta" => {
                    for (key, value) in attrs {
                        match key.as_str() {
                            "xmlns:x" => ensure!(value == META_URI, "unexpected xmpmeta namespace"),
                            "x:xmptk" => doc.toolkit = value,
                            other => bail!("unexpected attribute {other} on x:xmpmeta"),
                        }
                    }
                }
                "rdf:RDF" => {
                    for (key, value) in attrs {
                        ensure!(
                            key == "xmlns:rdf" && value == RDF_URI,
                            "unexpected attribute {key} on rdf:RDF"
                        );
                    }
                }
                "rdf:Description" => {
                    ensure!(!seen_description, "more than one rdf:Description");
                    seen_description = true;
                    for (key, value) in attrs {
                        if key == "rdf:about" {
                            doc.about = value;
                        } else if let Some(prefix) = key.strip_prefix("xmlns:") {
                            doc.namespaces.push((prefix.to_owned(), value));
                        } else {
                            doc.properties.push((key, value));
                        }
                    }
                }
                tag if ArrayKind::from_tag(tag).is_some() => {
                    ensure!(property.is_some(), "{tag} outside a property");
                    ensure!(array.is_none(), "nested arrays are not supported");
                    ensure!(attrs.is_empty(), "attributes on {tag}");
                    array = Some(Array {
                        kind: ArrayKind::from_tag(tag).expect("checked"),
                        items: Vec::new(),
                    });
                }
                "rdf:li" => {
                    let list = array.as_mut().context("rdf:li outside an array")?;
                    if empty {
                        list.items.push(Item::Struct(attrs));
                    } else {
                        let lang = match attrs.as_slice() {
                            [] => None,
                            [(key, value)] if key == "xml:lang" => Some(value.clone()),
                            _ => bail!("an rdf:li with both text and fields is not supported"),
                        };
                        text_item = Some((lang, String::new()));
                    }
                }
                _ => {
                    ensure!(seen_description, "unexpected element {name}");
                    ensure!(
                        property.is_none(),
                        "{name} inside {}: nested structures are not supported",
                        property.as_deref().unwrap_or_default()
                    );
                    ensure!(
                        attrs.is_empty() && !empty,
                        "property {name} is not an array"
                    );
                    property = Some(name);
                }
            }
        }
        ensure!(seen_description, "no rdf:Description");
        Ok(doc)
    }

    /// The document in exiv2's layout, as darktable writes it.
    pub fn to_xml(&self) -> String {
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        let _ = writeln!(
            out,
            "<x:xmpmeta xmlns:x=\"{META_URI}\" x:xmptk=\"{}\">",
            escape(&self.toolkit)
        );
        let _ = writeln!(out, " <rdf:RDF xmlns:rdf=\"{RDF_URI}\">");
        let _ = write!(
            out,
            "  <rdf:Description rdf:about=\"{}\"",
            escape(&self.about)
        );
        for (prefix, uri) in &self.namespaces {
            let _ = write!(out, "\n    xmlns:{prefix}=\"{}\"", escape(uri));
        }
        for (name, value) in &self.properties {
            let _ = write!(out, "\n   {name}=\"{}\"", escape(value));
        }
        if self.arrays.is_empty() {
            out.push_str("/>\n");
        } else {
            out.push_str(">\n");
            for (name, array) in &self.arrays {
                let _ = writeln!(out, "   <{name}>");
                if array.items.is_empty() {
                    let _ = writeln!(out, "    <{}/>", array.kind.tag());
                } else {
                    let _ = writeln!(out, "    <{}>", array.kind.tag());
                    for item in &array.items {
                        match item {
                            Item::Text { lang: None, text } => {
                                let _ = writeln!(out, "     <rdf:li>{}</rdf:li>", escape(text));
                            }
                            Item::Text {
                                lang: Some(lang),
                                text,
                            } => {
                                let _ = writeln!(
                                    out,
                                    "     <rdf:li xml:lang=\"{}\">{}</rdf:li>",
                                    escape(lang),
                                    escape(text)
                                );
                            }
                            Item::Struct(fields) => {
                                out.push_str("     <rdf:li");
                                for (key, value) in fields {
                                    let _ = write!(out, "\n      {key}=\"{}\"", escape(value));
                                }
                                out.push_str("/>\n");
                            }
                        }
                    }
                    let _ = writeln!(out, "    </{}>", array.kind.tag());
                }
                let _ = writeln!(out, "   </{name}>");
            }
            out.push_str("  </rdf:Description>\n");
        }
        out.push_str(" </rdf:RDF>\n</x:xmpmeta>\n");
        out
    }
}

/// XML escaping as the XMP toolkit writes it: `&`, `<`, `>`, `"`, and tab, newline and carriage return
/// as character references.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="XMP Core 4.4.0-Exiv2">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:darktable="http://darktable.sf.net/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
   xmp:Rating="1"
   darktable:history_end="1">
   <darktable:masks_history>
    <rdf:Seq/>
   </darktable:masks_history>
   <darktable:history>
    <rdf:Seq>
     <rdf:li
      darktable:num="0"
      darktable:operation="exposure"/>
    </rdf:Seq>
   </darktable:history>
   <dc:title>
    <rdf:Alt>
     <rdf:li xml:lang="x-default">Fuji &amp; &lt;sky&gt;</rdf:li>
    </rdf:Alt>
   </dc:title>
   <dc:subject>
    <rdf:Bag>
     <rdf:li>darktable</rdf:li>
    </rdf:Bag>
   </dc:subject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#;

    #[test]
    fn a_document_reads_and_writes_back_identically() {
        let doc = Document::parse(SMALL).unwrap();
        assert_eq!(doc.property("xmp:Rating"), Some("1"));
        assert_eq!(doc.namespaces.len(), 3);
        assert_eq!(doc.array("darktable:masks_history").unwrap().items.len(), 0);
        assert_eq!(
            doc.array("dc:title").unwrap().items[0],
            Item::Text {
                lang: Some("x-default".into()),
                text: "Fuji & <sky>".into()
            }
        );
        assert_eq!(doc.to_xml(), SMALL);
    }

    #[test]
    fn special_characters_survive_a_round_trip() {
        let mut doc = Document::parse(SMALL).unwrap();
        doc.set_property("darktable:note", "a \"b\" & c\nd\te");
        let again = Document::parse(&doc.to_xml()).unwrap();
        assert_eq!(again.property("darktable:note"), Some("a \"b\" & c\nd\te"));
        assert_eq!(again, doc);
    }

    #[test]
    fn deeper_structures_are_refused() {
        let nested = SMALL.replace(
            "<rdf:li>darktable</rdf:li>",
            "<rdf:li><rdf:Bag><rdf:li>x</rdf:li></rdf:Bag></rdf:li>",
        );
        assert!(Document::parse(&nested).is_err());
    }
}
