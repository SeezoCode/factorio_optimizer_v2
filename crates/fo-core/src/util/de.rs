//! Lenient JSON readers for game data written by the exporter mod (Lua tables as JSON).
//!
//! The Kotlin version read game data with Gson and a `ListOrObjectAdapterFactory`: an empty Lua table is written as
//! `{}`, so wherever a list is expected an object (any object) reads as an empty list, and `null` as no list.

use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use std::fmt;
use std::marker::PhantomData;

struct LenientVec<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for LenientVec<T> {
    type Value = Option<Vec<T>>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a list, an object (read as an empty list) or null")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut v = Vec::with_capacity(seq.size_hint().unwrap_or(0));
        while let Some(x) = seq.next_element()? {
            v.push(x);
        }
        Ok(Some(v))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Some(Vec::new()))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(LenientVec(PhantomData))
    }
}

/// A list field: a list, `{}` (empty), or `null` (empty).
pub fn lenient_vec<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    Ok(d.deserialize_option(LenientVec(PhantomData))?
        .unwrap_or_default())
}

/// An optional list field: a list, `{}` (empty list), or `null` (none).
pub fn lenient_opt_vec<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<Vec<T>>, D::Error> {
    d.deserialize_option(LenientVec(PhantomData))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize, Debug, PartialEq)]
    struct S {
        #[serde(default, deserialize_with = "lenient_vec")]
        a: Vec<i32>,
        #[serde(default, deserialize_with = "lenient_opt_vec")]
        b: Option<Vec<i32>>,
    }

    #[test]
    fn lists_objects_and_nulls() {
        let s: S = serde_json::from_str(r#"{"a": [1, 2], "b": {}}"#).unwrap();
        assert_eq!(
            s,
            S {
                a: vec![1, 2],
                b: Some(vec![])
            }
        );
        let s: S = serde_json::from_str(r#"{"a": {"1": 5}, "b": null}"#).unwrap();
        assert_eq!(s, S { a: vec![], b: None });
        let s: S = serde_json::from_str(r#"{"a": null}"#).unwrap();
        assert_eq!(s, S { a: vec![], b: None });
        let s: S = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(s, S { a: vec![], b: None });
    }
}
