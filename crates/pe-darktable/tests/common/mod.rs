//! Comparing what dtpilot writes with what darktable wrote.

/// `text` as it is to be compared: on Linux, where dtpilot and darktable use the same zlib, exactly.
/// Elsewhere zlib may compress the same settings into other bytes, so there
/// every compressed parameter string is replaced by what is in it.
pub fn comparable(text: &str) -> String {
    if cfg!(target_os = "linux") {
        return text.to_owned();
    }
    let is_blob = |c: char| c.is_ascii_alphanumeric() || "+/=".contains(c);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(is_blob) {
        let word = &rest[start..];
        let end = word.find(|c| !is_blob(c)).unwrap_or(word.len());
        out += &rest[..start];
        match word[..end].strip_prefix("gz") {
            Some(blob) if blob.len() > 8 => match pe_darktable::decode_blob(&word[..end]) {
                Ok(bytes) => out += &format!("{bytes:02x?}"),
                Err(_) => out += &word[..end],
            },
            _ => out += &word[..end],
        }
        rest = &word[end..];
    }
    out + rest
}
