//! RFC 8785 JSON Canonicalization Scheme with duplicate-key rejection.

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::fmt;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum JcsError {
    #[error("invalid JSON: {0}")]
    Parse(String),
    #[error("non-finite number")]
    NonFinite,
}

/// Parse JSON, rejecting duplicate object keys anywhere in the document.
pub fn parse_strict(input: &[u8]) -> Result<Value, JcsError> {
    let mut de = serde_json::Deserializer::from_slice(input);
    let v = StrictValue::deserialize(&mut de).map_err(|e| JcsError::Parse(e.to_string()))?;
    de.end().map_err(|e| JcsError::Parse(e.to_string()))?;
    Ok(v.0)
}

struct StrictValue(Value);

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(StrictVisitor)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = StrictValue;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON value")
    }
    fn visit_bool<E>(self, v: bool) -> Result<StrictValue, E> {
        Ok(StrictValue(Value::Bool(v)))
    }
    fn visit_i64<E>(self, v: i64) -> Result<StrictValue, E> {
        Ok(StrictValue(Value::Number(v.into())))
    }
    fn visit_u64<E>(self, v: u64) -> Result<StrictValue, E> {
        Ok(StrictValue(Value::Number(v.into())))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<StrictValue, E> {
        Number::from_f64(v)
            .map(|n| StrictValue(Value::Number(n)))
            .ok_or_else(|| E::custom("non-finite number"))
    }
    fn visit_str<E>(self, v: &str) -> Result<StrictValue, E> {
        Ok(StrictValue(Value::String(v.to_owned())))
    }
    fn visit_string<E>(self, v: String) -> Result<StrictValue, E> {
        Ok(StrictValue(Value::String(v)))
    }
    fn visit_unit<E>(self) -> Result<StrictValue, E> {
        Ok(StrictValue(Value::Null))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<StrictValue, A::Error> {
        let mut out = Vec::new();
        while let Some(StrictValue(v)) = seq.next_element()? {
            out.push(v);
        }
        Ok(StrictValue(Value::Array(out)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<StrictValue, A::Error> {
        let mut out = Map::new();
        while let Some(k) = map.next_key::<String>()? {
            if out.contains_key(&k) {
                return Err(de::Error::custom(format!("duplicate key {k:?}")));
            }
            let StrictValue(v) = map.next_value()?;
            out.insert(k, v);
        }
        Ok(StrictValue(Value::Object(out)))
    }
}

/// The RFC 8785 canonical form of `v`: object keys sorted by UTF-16 code
/// units, numbers printed as ECMAScript prints IEEE-754 doubles, no
/// whitespace. Delegates to `serde_json_canonicalizer`.
pub fn canonicalize(v: &Value) -> Result<String, JcsError> {
    serde_json_canonicalizer::to_string(v).map_err(|_| JcsError::NonFinite)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc8785_basics() {
        let v = parse_strict(br#"{"b":[1.0,-0,1e21,"\u00e9\n"],"a":{"z":null,"y":true}}"#).unwrap();
        assert_eq!(
            canonicalize(&v).unwrap(),
            "{\"a\":{\"y\":true,\"z\":null},\"b\":[1,0,1e+21,\"\u{e9}\\n\"]}"
        );
    }

    #[test]
    fn utf16_key_order() {
        // UTF-16: surrogate 0xD83D < 0xE000, so the emoji sorts first
        // (UTF-8 byte order would put it last).
        let v = parse_strict("{\"\u{e000}\":1,\"\u{1f600}\":2}".as_bytes()).unwrap();
        assert_eq!(
            canonicalize(&v).unwrap(),
            "{\"\u{1f600}\":2,\"\u{e000}\":1}"
        );
    }

    #[test]
    fn nested_duplicate_rejected() {
        assert!(parse_strict(br#"{"a":{"x":1,"x":2}}"#).is_err());
    }
}
