//! Port of src/main/kotlin/emit/Encode.kt: blueprint strings ("0" + base64 of zlib-compressed JSON).

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::io::{Read, Write};

/// JSON -> blueprint string: zlib (the default level, as Java's Deflater), base64, version byte '0'.
pub fn compress_and_encode(json: &str) -> String {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(json.as_bytes()).expect("compress to memory");
    format!("0{}", STANDARD.encode(z.finish().expect("compress to memory")))
}

/// Inverse of [compress_and_encode]: strips the version byte, base64-decodes and inflates to JSON.
pub fn decode_to_json(blueprint_string: &str) -> Result<String> {
    let trimmed = blueprint_string.trim();
    if !trimmed.starts_with('0') {
        let first = trimmed.chars().next().map(|c| c.to_string()).unwrap_or_else(|| "null".into());
        bail!("Unknown blueprint string version '{}'", first);
    }
    let compressed = STANDARD.decode(&trimmed[1..]).context("Not a blueprint string (base64)")?;
    let mut out = String::new();
    ZlibDecoder::new(&compressed[..]).read_to_string(&mut out).context("Truncated blueprint string")?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = compress_and_encode(r#"{"blueprint":{"label":"x"}}"#);
        assert!(s.starts_with("0eJ")); // zlib, default level (as Java's Deflater)
        assert_eq!(decode_to_json(&format!("  {}\n", s)).unwrap(), r#"{"blueprint":{"label":"x"}}"#);
        assert!(decode_to_json("1abc").is_err());
        assert!(decode_to_json(&s[..s.len() - 8]).is_err());
    }
}
