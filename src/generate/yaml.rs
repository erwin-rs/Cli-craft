//! YAML into JSON values. Integers wider than 64 bits become floats, so one oversized
//! limit in a large API description does not discard the whole document.
use super::*;
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number};

struct Lenient(Value);

struct Any;
impl<'de> Visitor<'de> for Any {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a YAML value")
    }
    fn visit_bool<E: Error>(self, v: bool) -> Result<Value, E> {
        Ok(json!(v))
    }
    fn visit_i64<E: Error>(self, v: i64) -> Result<Value, E> {
        Ok(json!(v))
    }
    fn visit_u64<E: Error>(self, v: u64) -> Result<Value, E> {
        Ok(json!(v))
    }
    fn visit_i128<E: Error>(self, v: i128) -> Result<Value, E> {
        self.visit_f64(v as f64)
    }
    fn visit_u128<E: Error>(self, v: u128) -> Result<Value, E> {
        self.visit_f64(v as f64)
    }
    fn visit_f64<E: Error>(self, v: f64) -> Result<Value, E> {
        Ok(Number::from_f64(v).map_or(Value::Null, Value::Number))
    }
    fn visit_str<E: Error>(self, v: &str) -> Result<Value, E> {
        Ok(json!(v))
    }
    fn visit_unit<E: Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E: Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut out = vec![];
        while let Some(Lenient(v)) = seq.next_element()? {
            out.push(v);
        }
        Ok(Value::Array(out))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut out = Map::new();
        // Response codes are often written as bare numbers.
        while let Some((Lenient(key), Lenient(value))) = map.next_entry()? {
            let key = match key {
                Value::String(s) => s,
                Value::Array(_) | Value::Object(_) => {
                    return Err(A::Error::custom("mapping keys must be scalars"));
                }
                other => other.to_string(),
            };
            out.insert(key, value);
        }
        Ok(Value::Object(out))
    }
}
impl<'de> Deserialize<'de> for Lenient {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(Any).map(Lenient)
    }
}

pub(crate) fn parse(raw: &[u8]) -> Result<Value> {
    let text = std::str::from_utf8(raw).context("expected UTF-8 YAML")?;
    let options = serde_saphyr::options! {
        budget: None,
        // `n`, `no` and `NO` are ordinary words, such as a parameter name or a country.
        strict_booleans: true,
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::LastWins,
        emit_comments: false,
        with_snippet: false,
    };
    serde_saphyr::from_str_with_options::<Lenient>(text, options)
        .map(|v| v.0)
        .map_err(|e| anyhow::anyhow!("invalid YAML: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_documents_with_wide_integers_bare_codes_and_anchors() {
        let doc = parse(
            b"a: &x {type: integer, maximum: 18446744073709551616}\nb: {<<: *x, minimum: -9223372036854775809}\nresponses:\n  200: ok\n  default: yes\nv: '3.0'\nn: 12\ncountry: NO\nflag: true\n",
        )
        .unwrap();
        assert_eq!(doc["b"]["type"], "integer");
        assert!(doc["a"]["maximum"].as_f64().unwrap() > 1e19);
        assert_eq!(doc["responses"]["200"], "ok");
        assert_eq!(doc["v"], "3.0");
        assert_eq!(doc["n"], 12);
        assert_eq!(doc["country"], "NO");
        assert_eq!(doc["flag"], true);
        assert!(parse(b"a: [1").is_err());
    }
}
