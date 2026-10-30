//! Bytes on the wire: base64 chunks, each of at most 64 KiB of bytes.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The most bytes one chunk carries.
pub const CHUNK: usize = 64 * 1024;

/// Bytes, carried as an array of base64 strings ([RFC 4648 §4]); each decodes
/// to at most [`CHUNK`] bytes.
///
/// [RFC 4648 §4]: https://www.rfc-editor.org/rfc/rfc4648#section-4
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.0.chunks(CHUNK).map(|chunk| STANDARD.encode(chunk)))
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Bytes, D::Error> {
        let mut bytes = Vec::new();
        for chunk in Vec::<String>::deserialize(d)? {
            let decoded = STANDARD.decode(chunk).map_err(serde::de::Error::custom)?;
            if decoded.len() > CHUNK {
                return Err(serde::de::Error::custom("a chunk over 64 KiB"));
            }
            bytes.extend(decoded);
        }
        Ok(Bytes(bytes))
    }
}

impl schemars::JsonSchema for Bytes {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Bytes".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "array",
            "description": "bytes, as base64 chunks of at most 64 KiB each",
            "items": { "type": "string", "contentEncoding": "base64" },
        })
    }
}
