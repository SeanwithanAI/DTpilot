//! Decoding and encoding darktable's parameter blobs.
//!
//! darktable stores each module's settings as the raw bytes of a C struct, whose layout depends on
//! the module and its version. The layouts are kept as text in `layouts/darktable-5.6.2.txt`
//! (ported from darktable's source) and read by a small parser for that subset of C. A blob is
//! decoded only if its length equals the size of its layout, so a wrong layout cannot pass
//! unnoticed.

use std::collections::HashMap;
use std::sync::OnceLock;

use anyhow::{Context, Result, bail, ensure};

const LAYOUT_TEXT: &str = include_str!("../layouts/darktable-5.6.2.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Primitive {
    Float,
    Int,
    UInt,
    U16,
    Char,
}

impl Primitive {
    fn size(self) -> usize {
        match self {
            Self::Float | Self::Int | Self::UInt => 4,
            Self::U16 => 2,
            Self::Char => 1,
        }
    }
}

#[derive(Clone, Debug)]
enum FieldType {
    Primitive(Primitive),
    Struct(String),
}

#[derive(Clone, Debug)]
struct Field {
    name: String,
    ty: FieldType,
    dims: Vec<usize>,
}

/// The layout of one C struct.
#[derive(Clone, Debug)]
struct Layout {
    fields: Vec<Field>,
    size: usize,
    align: usize,
}

/// Every layout in the data file.
#[derive(Debug)]
pub struct Layouts {
    structs: HashMap<String, Layout>,
    params: HashMap<(String, u32), Layout>,
    blend: HashMap<u32, Layout>,
}

/// A decoded value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Float(f32),
    Int(i32),
    UInt(u32),
    U16(u16),
    /// A `char` array, up to its first NUL byte.
    Text(String),
    List(Vec<Value>),
    Struct(Fields),
}

/// The named fields of a decoded struct, in declaration order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fields(pub Vec<(String, Value)>);

impl Fields {
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    /// A number field as `f64` (floats and integers alike).
    pub fn number(&self, name: &str) -> Result<f64> {
        self.get(name)
            .with_context(|| format!("no field `{name}`"))?
            .number()
            .with_context(|| format!("field `{name}` is not a number"))
    }

    pub fn list(&self, name: &str) -> Result<&[Value]> {
        match self.get(name) {
            Some(Value::List(items)) => Ok(items),
            _ => bail!("no list field `{name}`"),
        }
    }

    pub fn text(&self, name: &str) -> Result<&str> {
        match self.get(name) {
            Some(Value::Text(text)) => Ok(text),
            _ => bail!("no text field `{name}`"),
        }
    }

    /// The numbers of a (possibly nested) list field, flattened in memory order.
    pub fn numbers(&self, name: &str) -> Result<Vec<f64>> {
        let mut out = Vec::new();
        flatten(
            self.get(name)
                .with_context(|| format!("no field `{name}`"))?,
            &mut out,
        )?;
        Ok(out)
    }
}

fn flatten(value: &Value, out: &mut Vec<f64>) -> Result<()> {
    match value {
        Value::List(items) => items.iter().try_for_each(|v| flatten(v, out)),
        Value::Struct(fields) => fields.0.iter().try_for_each(|(_, v)| flatten(v, out)),
        other => {
            out.push(other.number().context("not a number")?);
            Ok(())
        }
    }
}

impl Value {
    pub fn number(&self) -> Option<f64> {
        match *self {
            Self::Float(v) => Some(f64::from(v)),
            Self::Int(v) => Some(f64::from(v)),
            Self::UInt(v) => Some(f64::from(v)),
            Self::U16(v) => Some(f64::from(v)),
            _ => None,
        }
    }

    pub fn fields(&self) -> Option<&Fields> {
        match self {
            Self::Struct(fields) => Some(fields),
            _ => None,
        }
    }
}

/// The layouts, parsed once.
pub fn layouts() -> &'static Layouts {
    static LAYOUTS: OnceLock<Layouts> = OnceLock::new();
    LAYOUTS.get_or_init(|| Layouts::parse(LAYOUT_TEXT).expect("the built-in layout file parses"))
}

fn parse_field(line: &str) -> Result<Vec<(String, String, Vec<usize>)>> {
    let line = line.trim().strip_suffix(';').context("missing `;`")?;
    let (ty, names) = line.split_once(' ').context("missing field name")?;
    names
        .split(',')
        .map(|declarator| {
            let declarator = declarator.trim();
            let (name, rest) = declarator
                .split_once('[')
                .map_or((declarator, ""), |(n, r)| (n, r));
            let mut dims = Vec::new();
            if !rest.is_empty() {
                for dim in format!("[{rest}").split('[').skip(1) {
                    let dim = dim.strip_suffix(']').context("bad array size")?;
                    dims.push(dim.parse().context("array size is not a number")?);
                }
            }
            ensure!(
                !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_'),
                "bad field name `{name}`"
            );
            Ok((ty.to_owned(), name.to_owned(), dims))
        })
        .collect()
}

impl Layouts {
    fn parse(text: &str) -> Result<Self> {
        let mut out = Self {
            structs: HashMap::new(),
            params: HashMap::new(),
            blend: HashMap::new(),
        };
        enum Target {
            Struct(String),
            Params(String, u32, usize),
            Blend(u32, usize),
        }
        let mut current: Option<(Target, Vec<Field>)> = None;
        let finish = |out: &mut Self, done: Option<(Target, Vec<Field>)>| -> Result<()> {
            let Some((target, fields)) = done else {
                return Ok(());
            };
            let layout = out.layout_of(fields)?;
            match target {
                Target::Struct(name) => {
                    out.structs.insert(name, layout);
                }
                Target::Params(op, version, size) => {
                    ensure!(
                        layout.size == size,
                        "{op} v{version}: fields add up to {} bytes, file says {size}",
                        layout.size
                    );
                    out.params.insert((op, version), layout);
                }
                Target::Blend(version, size) => {
                    ensure!(
                        layout.size == size,
                        "blend v{version}: fields add up to {} bytes, file says {size}",
                        layout.size
                    );
                    out.blend.insert(version, layout);
                }
            }
            Ok(())
        };
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let context = || format!("layout file line {}", number + 1);
            if let Some(header) = line.strip_prefix('@') {
                finish(&mut out, current.take()).with_context(context)?;
                let words: Vec<&str> = header.split_whitespace().collect();
                let target = match words.as_slice() {
                    ["struct", name] => Target::Struct((*name).to_owned()),
                    ["params", op, version, "size", size] => Target::Params(
                        (*op).to_owned(),
                        version.parse().with_context(context)?,
                        size.parse().with_context(context)?,
                    ),
                    ["blend", version, "size", size] => Target::Blend(
                        version.parse().with_context(context)?,
                        size.parse().with_context(context)?,
                    ),
                    _ => bail!("{}: unknown header `{line}`", context()),
                };
                current = Some((target, Vec::new()));
                continue;
            }
            let (_, fields) = current
                .as_mut()
                .with_context(|| format!("{}: field outside a block", context()))?;
            for (ty, name, dims) in parse_field(line).with_context(context)? {
                let ty = match ty.as_str() {
                    "float" => FieldType::Primitive(Primitive::Float),
                    "int" => FieldType::Primitive(Primitive::Int),
                    "uint" => FieldType::Primitive(Primitive::UInt),
                    "u16" => FieldType::Primitive(Primitive::U16),
                    "char" => FieldType::Primitive(Primitive::Char),
                    other => FieldType::Struct(other.to_owned()),
                };
                fields.push(Field { name, ty, dims });
            }
        }
        finish(&mut out, current.take())?;
        Ok(out)
    }

    fn size_align(&self, ty: &FieldType) -> Result<(usize, usize)> {
        Ok(match ty {
            FieldType::Primitive(p) => (p.size(), p.size()),
            FieldType::Struct(name) => {
                let layout = self
                    .structs
                    .get(name)
                    .with_context(|| format!("unknown struct `{name}` (define it before use)"))?;
                (layout.size, layout.align)
            }
        })
    }

    fn layout_of(&self, fields: Vec<Field>) -> Result<Layout> {
        let (mut offset, mut align) = (0usize, 1usize);
        for field in &fields {
            let (size, a) = self.size_align(&field.ty)?;
            offset = offset.next_multiple_of(a) + size * field.dims.iter().product::<usize>();
            align = align.max(a);
        }
        Ok(Layout {
            fields,
            size: offset.next_multiple_of(align),
            align,
        })
    }

    /// Whether a layout is known for this module version.
    pub fn has_params(&self, operation: &str, version: u32) -> bool {
        self.params.contains_key(&(operation.to_owned(), version))
    }

    /// Size in bytes of a module version's parameters.
    pub fn params_size(&self, operation: &str, version: u32) -> Option<usize> {
        self.params
            .get(&(operation.to_owned(), version))
            .map(|l| l.size)
    }

    /// Number of module versions with a layout.
    pub fn params_count(&self) -> usize {
        self.params.len()
    }

    /// Decodes a module's `op_params`.
    pub fn decode_params(&self, operation: &str, version: u32, blob: &[u8]) -> Result<Fields> {
        let layout = self
            .params
            .get(&(operation.to_owned(), version))
            .with_context(|| {
                format!("no layout for darktable module {operation} version {version}")
            })?;
        self.decode(layout, blob)
            .with_context(|| format!("{operation} version {version}"))
    }

    /// Decodes `blendop_params`. Version 0, written by very old darktable, is version 1.
    pub fn decode_blend(&self, version: u32, blob: &[u8]) -> Result<Fields> {
        let version = version.max(1);
        let layout = self
            .blend
            .get(&version)
            .with_context(|| format!("no layout for blend parameters version {version}"))?;
        self.decode(layout, blob)
            .with_context(|| format!("blend version {version}"))
    }

    /// Encodes a module's `op_params` from named fields, which must be exactly the layout's fields in
    /// order, with values of the right types. Padding and unused bytes are zero.
    pub fn encode_params(&self, operation: &str, version: u32, fields: &Fields) -> Result<Vec<u8>> {
        self.encode_params_onto(operation, version, None, fields)
    }

    /// Like [`Layouts::encode_params`], but starting from an existing blob of the same version:
    /// padding, bytes after a text's end and texts that did not change are kept from `base`, so
    /// encoding a blob's own decoded fields onto it gives back the same bytes.
    pub fn encode_params_onto(
        &self,
        operation: &str,
        version: u32,
        base: Option<&[u8]>,
        fields: &Fields,
    ) -> Result<Vec<u8>> {
        let layout = self
            .params
            .get(&(operation.to_owned(), version))
            .with_context(|| {
                format!("no layout for darktable module {operation} version {version}")
            })?;
        self.encode(layout, base, fields)
            .with_context(|| format!("{operation} version {version}"))
    }

    /// Encodes `blendop_params`; see [`Layouts::encode_params_onto`].
    pub fn encode_blend(
        &self,
        version: u32,
        base: Option<&[u8]>,
        fields: &Fields,
    ) -> Result<Vec<u8>> {
        let version = version.max(1);
        let layout = self
            .blend
            .get(&version)
            .with_context(|| format!("no layout for blend parameters version {version}"))?;
        self.encode(layout, base, fields)
            .with_context(|| format!("blend version {version}"))
    }

    fn encode(&self, layout: &Layout, base: Option<&[u8]>, fields: &Fields) -> Result<Vec<u8>> {
        let mut out = match base {
            Some(base) => {
                ensure!(
                    base.len() == layout.size,
                    "the base parameters are {} bytes, the layout has {}",
                    base.len(),
                    layout.size
                );
                base.to_vec()
            }
            None => vec![0; layout.size],
        };
        self.write_struct(layout, fields, &mut out)?;
        Ok(out)
    }

    fn write_struct(&self, layout: &Layout, fields: &Fields, bytes: &mut [u8]) -> Result<()> {
        ensure!(
            fields.0.len() == layout.fields.len(),
            "{} fields given, the layout has {}",
            fields.0.len(),
            layout.fields.len()
        );
        let mut offset = 0usize;
        for (field, (name, value)) in layout.fields.iter().zip(&fields.0) {
            ensure!(
                *name == field.name,
                "field `{name}` given where the layout has `{}`",
                field.name
            );
            let (size, align) = self.size_align(&field.ty)?;
            offset = offset.next_multiple_of(align);
            let total = size * field.dims.iter().product::<usize>();
            self.write_array(
                &field.ty,
                &field.dims,
                value,
                &mut bytes[offset..offset + total],
            )
            .with_context(|| format!("field `{name}`"))?;
            offset += total;
        }
        Ok(())
    }

    fn write_array(
        &self,
        ty: &FieldType,
        dims: &[usize],
        value: &Value,
        bytes: &mut [u8],
    ) -> Result<()> {
        let text = matches!(ty, FieldType::Primitive(Primitive::Char));
        match dims {
            [] => self.write_one(ty, value, bytes),
            [_] if text => {
                let Value::Text(text) = value else {
                    bail!("expected text, got {value:?}");
                };
                // Keep the bytes if they already read as this text (also keeps bytes after the end).
                if let Value::Text(current) = self.read_array(ty, dims, bytes)?
                    && current == *text
                {
                    return Ok(());
                }
                let utf8 = text.as_bytes();
                ensure!(
                    utf8.len() <= bytes.len(),
                    "text of {} bytes does not fit in {}",
                    utf8.len(),
                    bytes.len()
                );
                ensure!(!utf8.contains(&0), "text contains a NUL byte");
                bytes[..utf8.len()].copy_from_slice(utf8);
                if utf8.len() < bytes.len() {
                    bytes[utf8.len()] = 0;
                }
                Ok(())
            }
            [count, rest @ ..] => {
                let Value::List(items) = value else {
                    bail!("expected a list of {count}, got {value:?}");
                };
                ensure!(
                    items.len() == *count,
                    "expected a list of {count}, got {}",
                    items.len()
                );
                let step = bytes.len() / count;
                for (k, item) in items.iter().enumerate() {
                    self.write_array(ty, rest, item, &mut bytes[k * step..(k + 1) * step])
                        .with_context(|| format!("item {k}"))?;
                }
                Ok(())
            }
        }
    }

    fn write_one(&self, ty: &FieldType, value: &Value, bytes: &mut [u8]) -> Result<()> {
        match (ty, value) {
            (FieldType::Primitive(Primitive::Float), Value::Float(v)) => {
                bytes.copy_from_slice(&v.to_le_bytes());
            }
            (FieldType::Primitive(Primitive::Int), Value::Int(v)) => {
                bytes.copy_from_slice(&v.to_le_bytes());
            }
            (FieldType::Primitive(Primitive::UInt), Value::UInt(v)) => {
                bytes.copy_from_slice(&v.to_le_bytes());
            }
            (FieldType::Primitive(Primitive::U16), Value::U16(v)) => {
                bytes.copy_from_slice(&v.to_le_bytes());
            }
            (FieldType::Primitive(Primitive::Char), Value::Int(v)) => {
                let v = i8::try_from(*v).context("a char must be between -128 and 127")?;
                bytes[0] = v.to_le_bytes()[0];
            }
            (FieldType::Struct(name), Value::Struct(fields)) => {
                self.write_struct(&self.structs[name], fields, bytes)?;
            }
            (ty, value) => bail!("a {ty:?} field cannot hold {value:?}"),
        }
        Ok(())
    }

    fn decode(&self, layout: &Layout, blob: &[u8]) -> Result<Fields> {
        ensure!(
            blob.len() == layout.size,
            "parameters are {} bytes, the layout has {}",
            blob.len(),
            layout.size
        );
        self.read_struct(layout, blob)
    }

    fn read_struct(&self, layout: &Layout, bytes: &[u8]) -> Result<Fields> {
        let mut offset = 0usize;
        let mut fields = Vec::with_capacity(layout.fields.len());
        for field in &layout.fields {
            let (size, align) = self.size_align(&field.ty)?;
            offset = offset.next_multiple_of(align);
            let total = size * field.dims.iter().product::<usize>();
            let value = self.read_array(&field.ty, &field.dims, &bytes[offset..offset + total])?;
            fields.push((field.name.clone(), value));
            offset += total;
        }
        Ok(Fields(fields))
    }

    fn read_array(&self, ty: &FieldType, dims: &[usize], bytes: &[u8]) -> Result<Value> {
        // A char array is text along its last dimension.
        let text = matches!(ty, FieldType::Primitive(Primitive::Char));
        match dims {
            [] => self.read_one(ty, bytes),
            [_] if text => {
                let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
                Ok(Value::Text(
                    String::from_utf8_lossy(&bytes[..end]).into_owned(),
                ))
            }
            [count, rest @ ..] => {
                let step = bytes.len() / count;
                (0..*count)
                    .map(|k| self.read_array(ty, rest, &bytes[k * step..(k + 1) * step]))
                    .collect::<Result<_>>()
                    .map(Value::List)
            }
        }
    }

    fn read_one(&self, ty: &FieldType, bytes: &[u8]) -> Result<Value> {
        let four = || <[u8; 4]>::try_from(&bytes[..4]).expect("four bytes");
        Ok(match ty {
            FieldType::Primitive(Primitive::Float) => Value::Float(f32::from_le_bytes(four())),
            FieldType::Primitive(Primitive::Int) => Value::Int(i32::from_le_bytes(four())),
            FieldType::Primitive(Primitive::UInt) => Value::UInt(u32::from_le_bytes(four())),
            FieldType::Primitive(Primitive::U16) => {
                Value::U16(u16::from_le_bytes([bytes[0], bytes[1]]))
            }
            FieldType::Primitive(Primitive::Char) => Value::Int(i32::from(bytes[0] as i8)),
            FieldType::Struct(name) => Value::Struct(self.read_struct(&self.structs[name], bytes)?),
        })
    }
}

/// Decodes a parameter string as darktable writes it: `gz` plus two digits and base64 of zlib data
/// for larger blobs, otherwise hexadecimal.
pub fn decode_blob(text: &str) -> Result<Vec<u8>> {
    use std::io::Read;
    let text = text.trim();
    if let Some(rest) = text.strip_prefix("gz") {
        use base64::Engine;
        ensure!(rest.len() >= 2, "compressed parameters are cut short");
        let compressed = base64::engine::general_purpose::STANDARD
            .decode(&rest[2..])
            .context("compressed parameters are not base64")?;
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(compressed.as_slice())
            .read_to_end(&mut out)
            .context("compressed parameters are not valid zlib data")?;
        return Ok(out);
    }
    ensure!(
        text.len().is_multiple_of(2),
        "hexadecimal parameters have an odd length"
    );
    (0..text.len())
        .step_by(2)
        .map(|k| u8::from_str_radix(&text[k..k + 2], 16).context("parameters are not hexadecimal"))
        .collect()
}

/// Encodes parameter bytes as darktable writes them with its default setting `compress_xmp_tags =
/// only large entries`: above 100 bytes, `gz`, a two-digit compression factor and base64 of zlib data
/// at the default level; otherwise lowercase hexadecimal. darktable compresses with the system zlib
/// (zlib-ng on the owner's system), and so does this, so the text comes out byte for byte the same.
pub fn encode_blob(bytes: &[u8]) -> String {
    use std::io::Write;
    if bytes.len() > 100 {
        use base64::Engine;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(bytes).expect("writing to memory");
        let compressed = encoder.finish().expect("writing to memory");
        let factor = (bytes.len() / compressed.len() + 1).min(99);
        format!(
            "gz{factor:02}{}",
            base64::engine::general_purpose::STANDARD.encode(compressed)
        )
    } else {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_file_parses_and_every_size_matches_its_header() {
        // Parsing checks every declared size; this pins the coverage.
        let layouts = layouts();
        assert_eq!(layouts.params_count(), 88);
        assert_eq!(layouts.params_size("exposure", 6), Some(24));
        assert_eq!(layouts.params_size("tonecurve", 5), Some(520));
        assert!(layouts.blend.contains_key(&14));
    }

    #[test]
    fn hex_and_compressed_blobs_decode() {
        assert_eq!(decode_blob("00ff10").unwrap(), [0, 255, 16]);
        assert!(decode_blob("0g").is_err());
        assert!(decode_blob("abc").is_err());
        // darktable's default blend parameters of version 7, as written in a style.
        let blend = decode_blob("gz12eJxjYGBgkGAAgRNODESDBnsIHll8ANNSGQM=").unwrap();
        assert_eq!(blend.len(), 300);
        let fields = layouts().decode_blend(7, &blend).unwrap();
        assert_eq!(fields.number("opacity").unwrap(), 100.0);
    }

    #[test]
    fn exposure_parameters_decode_into_named_fields() {
        // exposure v6: mode 0, black 0, exposure +0.7, percentile 50, target -4, compensate 1.
        let mut blob = Vec::new();
        blob.extend(0i32.to_le_bytes());
        for v in [0.0f32, 0.7, 50.0, -4.0] {
            blob.extend(v.to_le_bytes());
        }
        blob.extend(1i32.to_le_bytes());
        let fields = layouts().decode_params("exposure", 6, &blob).unwrap();
        assert!((fields.number("exposure").unwrap() - 0.7).abs() < 1e-6);
        assert_eq!(fields.get("compensate_exposure_bias"), Some(&Value::Int(1)));
        // One byte short is refused, as is an unknown version.
        assert!(layouts().decode_params("exposure", 6, &blob[1..]).is_err());
        assert!(layouts().decode_params("exposure", 99, &blob).is_err());
    }

    #[test]
    fn nested_arrays_of_structs_and_text_decode() {
        let text = "@struct node\nfloat x;\nfloat y;\n\
                    @params demo 1 size 40\nnode nodes[2][2];\nchar name[6];\nu16 small;\n";
        let layouts = Layouts::parse(text).unwrap();
        let mut blob = Vec::new();
        for v in 0..8 {
            blob.extend((v as f32).to_le_bytes());
        }
        blob.extend(b"abc\0zz");
        blob.extend(7u16.to_le_bytes());
        let fields = layouts.decode_params("demo", 1, &blob).unwrap();
        assert_eq!(fields.text("name").unwrap(), "abc");
        assert_eq!(
            fields.numbers("nodes").unwrap(),
            [0., 1., 2., 3., 4., 5., 6., 7.]
        );
        let second = &fields.list("nodes").unwrap()[1];
        let Value::List(row) = second else { panic!() };
        assert_eq!(row[1].fields().unwrap().number("y").unwrap(), 7.0);
        // A wrong size in a header is caught when the file is read.
        assert!(Layouts::parse("@params bad 1 size 8\nfloat a;\n").is_err());
        // Padding: a char before a float is padded to four bytes.
        assert!(Layouts::parse("@params pad 1 size 8\nchar c[1];\nfloat a;\n").is_ok());
    }

    #[test]
    fn encoding_is_the_inverse_of_decoding() {
        let text = "@struct node\nfloat x;\nint y;\n\
                    @params demo 1 size 24\nnode nodes[2];\nchar name[6];\nu16 small;\n";
        let layouts = Layouts::parse(text).unwrap();
        let mut blob = Vec::new();
        blob.extend(1.5f32.to_le_bytes());
        blob.extend((-3i32).to_le_bytes());
        blob.extend(f32::NAN.to_le_bytes());
        blob.extend(7i32.to_le_bytes());
        blob.extend(b"ab\0zz\0");
        blob.extend(9u16.to_le_bytes());
        let fields = layouts.decode_params("demo", 1, &blob).unwrap();
        // Onto itself: identical, including the bytes after the text's end.
        assert_eq!(
            layouts
                .encode_params_onto("demo", 1, Some(&blob), &fields)
                .unwrap(),
            blob
        );
        // From zero: identical except those bytes.
        let fresh = layouts.encode_params("demo", 1, &fields).unwrap();
        assert_eq!(&fresh[..19], &blob[..19]);
        assert_eq!(&fresh[19..22], [0, 0, 0]);
        assert_eq!(&fresh[22..], &blob[22..]);

        // A changed value lands in the right place.
        let mut changed = fields.clone();
        changed.0[2].1 = Value::U16(300);
        let out = layouts
            .encode_params_onto("demo", 1, Some(&blob), &changed)
            .unwrap();
        assert_eq!(&out[22..], 300u16.to_le_bytes());
        assert_eq!(&out[..22], &blob[..22]);

        // Wrong names, types, counts and lengths are refused.
        let mut wrong = fields.clone();
        wrong.0[2].0 = "large".into();
        assert!(layouts.encode_params("demo", 1, &wrong).is_err());
        let mut wrong = fields.clone();
        wrong.0[2].1 = Value::Float(1.0);
        assert!(layouts.encode_params("demo", 1, &wrong).is_err());
        let mut wrong = fields.clone();
        wrong.0[1].1 = Value::Text("too long".into());
        assert!(layouts.encode_params("demo", 1, &wrong).is_err());
        let mut wrong = fields.clone();
        wrong.0.pop();
        assert!(layouts.encode_params("demo", 1, &wrong).is_err());
        assert!(layouts.encode_params("demo", 2, &fields).is_err());
    }

    #[test]
    fn blobs_are_written_as_darktable_writes_them() {
        assert_eq!(encode_blob(&[0, 255, 16]), "00ff10");
        assert_eq!(encode_blob(&[7; 100]).len(), 200);
        let text = "gz12eJxjYGBgkGAAgRNODESDBnsIHll8ANNSGQM=";
        assert_eq!(encode_blob(&decode_blob(text).unwrap()), text);
    }
}
