//! JSON output as the Kotlin version wrote it: four-space indents (kotlinx `prettyPrint`) and numbers as Java prints
//! doubles ("1.0", "1.0E-4"), so files written by both versions read the same side by side.

use serde::Serialize;
use serde_json::ser::{Formatter, Serializer};
use serde_json::Value;
use std::io::{self, Write};

use super::fmt::java_double;

/// A pretty formatter with a four-space indent and Java's double strings.
pub struct JavaPretty {
    level: usize,
    has_value: bool,
    pretty: bool,
}

impl JavaPretty {
    pub fn pretty() -> Self {
        JavaPretty { level: 0, has_value: false, pretty: true }
    }
    pub fn compact() -> Self {
        JavaPretty { level: 0, has_value: false, pretty: false }
    }
    fn indent<W: ?Sized + Write>(&self, w: &mut W) -> io::Result<()> {
        for _ in 0..self.level {
            w.write_all(b"    ")?;
        }
        Ok(())
    }
}

impl Formatter for JavaPretty {
    fn write_f64<W: ?Sized + Write>(&mut self, w: &mut W, value: f64) -> io::Result<()> {
        w.write_all(java_double(value).as_bytes())
    }
    fn write_f32<W: ?Sized + Write>(&mut self, w: &mut W, value: f32) -> io::Result<()> {
        w.write_all(java_double(value as f64).as_bytes())
    }
    fn begin_array<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.level += 1;
        self.has_value = false;
        w.write_all(b"[")
    }
    fn end_array<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.level -= 1;
        if self.has_value && self.pretty {
            w.write_all(b"\n")?;
            self.indent(w)?;
        }
        w.write_all(b"]")
    }
    fn begin_array_value<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if !first {
            w.write_all(b",")?;
        }
        if self.pretty {
            w.write_all(b"\n")?;
            self.indent(w)?;
        }
        Ok(())
    }
    fn end_array_value<W: ?Sized + Write>(&mut self, _w: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
    fn begin_object<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.level += 1;
        self.has_value = false;
        w.write_all(b"{")
    }
    fn end_object<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.level -= 1;
        if self.has_value && self.pretty {
            w.write_all(b"\n")?;
            self.indent(w)?;
        }
        w.write_all(b"}")
    }
    fn begin_object_key<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if !first {
            w.write_all(b",")?;
        }
        if self.pretty {
            w.write_all(b"\n")?;
            self.indent(w)?;
        }
        Ok(())
    }
    fn begin_object_value<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(if self.pretty { b": " } else { b":" })
    }
    fn end_object_value<W: ?Sized + Write>(&mut self, _w: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
}

fn write_with<T: Serialize + ?Sized>(v: &T, f: JavaPretty) -> String {
    let mut out = Vec::new();
    let mut ser = Serializer::with_formatter(&mut out, f);
    v.serialize(&mut ser).expect("JSON");
    String::from_utf8(out).expect("UTF-8")
}

/// Pretty JSON: four-space indents, Java's doubles.
pub fn pretty<T: Serialize + ?Sized>(v: &T) -> String {
    write_with(v, JavaPretty::pretty())
}

/// One-line JSON with Java's doubles.
pub fn compact<T: Serialize + ?Sized>(v: &T) -> String {
    write_with(v, JavaPretty::compact())
}

/// Reads [text] as a [T], with where in the file it went wrong ("route.pmult: unknown field ...").
pub fn read<T: serde::de::DeserializeOwned>(text: &str) -> anyhow::Result<T> {
    let mut de = serde_json::Deserializer::from_str(text);
    let v = serde_path_to_error::deserialize(&mut de).map_err(located)?;
    de.end()?;
    Ok(v)
}

/// Reads [v] as a [T], with where in it it went wrong.
pub fn read_value<T: serde::de::DeserializeOwned>(v: Value) -> anyhow::Result<T> {
    serde_path_to_error::deserialize(v).map_err(located)
}

fn located(e: serde_path_to_error::Error<serde_json::Error>) -> anyhow::Error {
    let path = e.path().to_string();
    if path == "." || path.is_empty() {
        anyhow::anyhow!("{}", e.inner())
    } else {
        anyhow::anyhow!("at {}: {}", path, e.inner())
    }
}

/// A value's JSON as a [Value] (for merging and comparing).
pub fn to_value<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("JSON")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kotlin_style() {
        let v = json!({"a": 1.0, "b": [1, 0.0001], "c": {}, "d": []});
        assert_eq!(
            pretty(&v),
            "{\n    \"a\": 1.0,\n    \"b\": [\n        1,\n        1.0E-4\n    ],\n    \"c\": {},\n    \"d\": []\n}"
        );
        assert_eq!(compact(&v), r#"{"a":1.0,"b":[1,1.0E-4],"c":{},"d":[]}"#);
    }

    #[test]
    fn errors_say_where() {
        #[derive(serde::Deserialize, Debug)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct In {
            b: i32,
        }
        #[derive(serde::Deserialize, Debug)]
        #[allow(dead_code)]
        struct Out {
            a: Vec<In>,
        }
        let e = read::<Out>(r#"{"a": [{"b": 1}, {"c": 2}]}"#).unwrap_err().to_string();
        assert!(e.starts_with("at a[1].c: unknown field `c`"), "{}", e);
        let e = read::<Out>(r#"{"a": [{"b": 1.5}]}"#).unwrap_err().to_string();
        assert!(e.starts_with("at a[0].b: invalid type"), "{}", e);
        assert!(read::<Out>(r#"{"a": []} x"#).is_err());
    }
}
