use super::{decode_json, LocalAgentStoreError};
use crate::local_agent_authorities::KernelAuthorityModel;
use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use std::fmt;

// With raw_value enabled, serde_json::Value reinterprets maps beginning with
// this key. Defer to the full decoder, including for escaped spellings.
fn check_key<E: serde::de::Error>(text: &str) -> Result<(), E> {
    if text == "$serde_json::private::RawValue" {
        return Err(E::custom("raw value requires full decoding"));
    }
    Ok(())
}

// Serde's IgnoredAny skips some number, Unicode and depth checks. Visit discarded
// values with the normal JSON decoder, without allocating their arrays or maps.
struct Discard;
impl<'de> Visitor<'de> for Discard {
    type Value = Self;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self, E> {
        check_key(text)?;
        Ok(self)
    }
    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self, A::Error> {
        while seq.next_element::<Self>()?.is_some() {}
        Ok(self)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self, A::Error> {
        while map.next_entry::<Self, Self>()?.is_some() {}
        Ok(self)
    }
}
impl<'de> Deserialize<'de> for Discard {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(Self)
    }
}

pub(super) fn selected_fields(
    encoded: &str,
    names: &[&str],
    code: &'static str,
) -> Result<Value, LocalAgentStoreError> {
    struct Fields<'a>(&'a [&'a str]);
    impl<'de> Visitor<'de> for Fields<'_> {
        type Value = Value;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a JSON object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
            let mut fields = Map::new();
            while let Some(key) = map.next_key::<String>()? {
                check_key(&key)?;
                if self.0.contains(&key.as_str()) {
                    fields.insert(key, map.next_value()?);
                } else {
                    map.next_value::<Discard>()?;
                }
            }
            Ok(Value::Object(fields))
        }
    }
    let mut decoder = serde_json::Deserializer::from_str(encoded);
    if let Ok(fields) = decoder.deserialize_map(Fields(names)) {
        if decoder.end().is_ok() {
            return Ok(fields);
        }
    }
    // Historical non-object payloads and invalid data retain the original
    // decoder's result, including its location and localized error.
    decode_json(encoded, code)
}

pub(super) fn provider_fact(encoded: &str) -> Result<Value, LocalAgentStoreError> {
    selected_fields(
        encoded,
        &KernelAuthorityModel::PROVIDER_FACT_FIELDS,
        "permission_model_restore_failed",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_provider_fact_preserves_full_decoder_semantics() {
        let deep = format!(r#"{{"unused":{}0{}}}"#, "[".repeat(150), "]".repeat(150));
        for input in [
            r#"{"purpose":"old","unused":[-1,0.5,{"a":"\u263a"}],"purpose":"agent","providerRequestId":{"id":2},"outcome":null}"#,
            "{}",
            "null",
            "[]",
            "42",
            r#"{"unused":1e999}"#,
            r#"{"unused":{"$serde_json::private::RawValue":false}}"#,
            r#"{"unused":[{"\u0024serde_json::private::RawValue":false}]}"#,
            r#"{"$serde_json::private::RawValue":"{\"purpose\":\"agent\"}"}"#,
            r#"{"unused":"\uD800"}"#,
            r#"{"unused":{"\uD800":4}}"#,
            r#"{"outcome":[],"x":true} trailing"#,
            &deep,
        ] {
            let select = |v: Value| {
                KernelAuthorityModel::PROVIDER_FACT_FIELDS
                    .iter()
                    .map(|k| v.get(*k).cloned().unwrap_or(Value::Null))
                    .collect::<Vec<_>>()
            };
            let outcome = |v: Result<Value, LocalAgentStoreError>| {
                v.map(select).map_err(|e| (e.code, e.message))
            };
            assert_eq!(
                outcome(provider_fact(input)),
                outcome(decode_json(input, "permission_model_restore_failed"))
            );
        }
    }
}
