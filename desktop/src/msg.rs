//! The control-channel message type.
//!
//! Parsing is not re-implemented: the HTTP server already ships a JSON parser (`tinyasr_server::payload`)
//! that handles surrogate pairs, escapes and malformed input, and it is covered by tests. This module adds
//! the two things that parser does not provide - a writer, and the typed accessors the backend wants - and
//! converts between the two representations.

use tinyasr_server::payload;

#[derive(Debug, Clone, PartialEq)]
pub enum V {
    Null,
    Bool(bool),
    Int(i64),
    Num(f64),
    Str(String),
    Arr(Vec<V>),
    Obj(Vec<(String, V)>),
}

impl Default for V {
    fn default() -> Self {
        V::Null
    }
}

// The builder takes `impl Into<V>` so call sites read as data. Without these the same call would need an
// explicit `V::Str(...)` at every field.
impl From<&str> for V {
    fn from(s: &str) -> V {
        V::Str(s.to_string())
    }
}
impl From<String> for V {
    fn from(s: String) -> V {
        V::Str(s)
    }
}
impl From<bool> for V {
    fn from(b: bool) -> V {
        V::Bool(b)
    }
}
impl From<i64> for V {
    fn from(n: i64) -> V {
        V::Int(n)
    }
}
impl From<i32> for V {
    fn from(n: i32) -> V {
        V::Int(n as i64)
    }
}
impl From<u32> for V {
    fn from(n: u32) -> V {
        V::Int(n as i64)
    }
}
impl From<usize> for V {
    fn from(n: usize) -> V {
        V::Int(n as i64)
    }
}
impl From<f64> for V {
    fn from(n: f64) -> V {
        V::Num(n)
    }
}
impl From<f32> for V {
    fn from(n: f32) -> V {
        V::Num(n as f64)
    }
}
impl From<Vec<V>> for V {
    fn from(a: Vec<V>) -> V {
        V::Arr(a)
    }
}

impl V {
    /// An empty object, ready to be filled in.
    pub fn obj() -> V {
        V::Obj(Vec::new())
    }

    /// Add a field. Later writes of the same key win, so a caller may override a default.
    pub fn set(self, key: &str, value: impl Into<V>) -> V {
        let mut v = match self {
            V::Obj(parts) => parts,
            other => return other.set_raw(key, value.into()),
        };
        match v.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value.into(),
            None => v.push((key.to_string(), value.into())),
        }
        V::Obj(v)
    }

    fn set_raw(self, key: &str, value: V) -> V {
        let mut v = match self {
            V::Obj(parts) => parts,
            _ => Vec::new(),
        };
        match v.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => v.push((key.to_string(), value)),
        }
        V::Obj(v)
    }

    pub fn arr(items: Vec<V>) -> V {
        V::Arr(items)
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        match self {
            V::Obj(parts) => parts.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            V::Str(s) => Some(s),
            _ => None,
        }
    }

    /// A string field with a fallback, trimmed.
    pub fn text(&self, key: &str, fallback: &str) -> String {
        self.get(key).and_then(V::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback).to_string()
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            V::Int(n) => Some(*n),
            V::Num(f) if f.fract() == 0.0 => Some(*f as i64),
            _ => None,
        }
    }

    pub fn int(&self, key: &str, fallback: i64) -> i64 {
        self.get(key).and_then(V::as_i64).unwrap_or(fallback)
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            V::Num(f) => Some(*f),
            V::Int(n) => Some(*n as f64),
            _ => None,
        }
    }

    pub fn num(&self, key: &str, fallback: f64) -> f64 {
        self.get(key).and_then(V::as_f64).unwrap_or(fallback)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            V::Bool(b) => Some(*b),
            V::Int(n) => Some(*n != 0),
            _ => None,
        }
    }

    pub fn boolean(&self, key: &str, fallback: bool) -> bool {
        self.get(key).and_then(V::as_bool).unwrap_or(fallback)
    }

    pub fn as_array(&self) -> Option<&Vec<V>> {
        match self {
            V::Arr(a) => Some(a),
            _ => None,
        }
    }

    /// Render to JSON. Strings are escaped minimally and correctly: control characters, quote and
    /// backslash. Everything else goes out as UTF-8, which JSON permits, so Arabic stays readable in logs.
    pub fn render(&self) -> String {
        let mut s = String::new();
        write_value(self, &mut s);
        s
    }
}

fn write_value(v: &V, out: &mut String) {
    match v {
        V::Null => out.push_str("null"),
        V::Bool(true) => out.push_str("true"),
        V::Bool(false) => out.push_str("false"),
        V::Int(n) => out.push_str(&n.to_string()),
        V::Num(f) => out.push_str(&render_float(*f)),
        V::Str(s) => write_string(s, out),
        V::Arr(items) => {
            out.push('[');
            for (i, it) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(it, out);
            }
            out.push(']');
        }
        V::Obj(parts) => {
            out.push('{');
            for (i, (k, val)) in parts.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(k, out);
                out.push(':');
                write_value(val, out);
            }
            out.push('}');
        }
    }
}

/// Numbers go out the way a human reads them: `1.0` as `1`, and no `1e-7` unless it really needs it.
fn render_float(f: f64) -> String {
    if f.is_nan() || f.is_infinite() {
        return "0".to_string();
    }
    if f.fract() == 0.0 && f.abs() < 9.2e18 {
        return (f as i64).to_string();
    }
    let mut s = format!("{f:.6}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Parse JSON through the server's parser, then lift it into [`V`].
pub fn parse(src: &str) -> Result<V, String> {
    let j = payload::parse(src.as_bytes()).map_err(|e| e.to_string())?;
    Ok(lift(&j))
}

fn lift(j: &payload::Json) -> V {
    match j {
        payload::Json::Null => V::Null,
        payload::Json::Bool(b) => V::Bool(*b),
        payload::Json::Num(n) => {
            if n.fract() == 0.0 && n.abs() < 9.2e18 {
                V::Int(*n as i64)
            } else {
                V::Num(*n)
            }
        }
        payload::Json::Str(s) => V::Str(s.clone()),
        payload::Json::Arr(a) => V::Arr(a.iter().map(lift).collect()),
        payload::Json::Obj(parts) => V::Obj(parts.iter().map(|(k, v)| (k.clone(), lift(v))).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_text_without_mangling_it() {
        let text = "مرحبا, this \"mixes\" languages\nwith a backslash \\ and a tab\t";
        let v = V::obj().set("text", text);
        let s = v.render();
        let back = parse(&s).unwrap();
        assert_eq!(back.get("text").and_then(V::as_str), Some(text));
    }

    #[test]
    fn numbers_render_readably() {
        assert_eq!(V::Num(1.0).render(), "1");
        assert_eq!(V::Num(0.25).render(), "0.25");
        assert_eq!(V::Int(-3).render(), "-3");
        assert_eq!(V::Bool(true).render(), "true");
    }

    #[test]
    fn accessors_are_case_insensitive_and_forgiving() {
        let v = parse(r#"{"a":{"b":"x"},"n":2,"f":1.5,"t":true,"s":" pad "}"#).unwrap();
        assert_eq!(v.get("A").and_then(|o| o.get("b")).and_then(V::as_str), Some("x"));
        assert_eq!(v.int("N", 0), 2);
        assert_eq!(v.num("f", 0.0), 1.5);
        assert!(v.boolean("t", false));
        assert_eq!(v.text("s", "-"), "pad");
        assert_eq!(v.text("missing", "fallback"), "fallback");
    }
}