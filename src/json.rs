//! The part of JSON that requests, reports and string literals use. Keys are
//! sorted, a repeated key keeps its last value, and numbers that are not
//! 64-bit integers keep their text.
use std::{
    borrow::Cow,
    fmt::{self, Write},
    ops::{Index, IndexMut},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Uint(u64),
    /// Always negative.
    Int(i64),
    Other(Box<str>),
    Text(String),
    Array(Vec<Value>),
    Object(Map),
}
use Value::*;

static NULL: Value = Null;
type Key = Cow<'static, str>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Map(Vec<(Key, Value)>);

impl Map {
    pub const fn new() -> Self {
        Self(Vec::new())
    }
    fn place(&self, key: &str) -> Result<usize, usize> {
        self.0.binary_search_by(|e| (*e.0).cmp(key))
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.place(key).ok().map(|i| &self.0[i].1)
    }
    /// The value of a key, which starts as null.
    #[inline(never)]
    pub fn slot(&mut self, key: impl Into<Key>) -> &mut Value {
        let key = key.into();
        let i = self.place(&key).unwrap_or_else(|i| {
            self.0.insert(i, (key, Null));
            i
        });
        &mut self.0[i].1
    }
    #[inline(never)]
    pub fn insert(&mut self, key: impl Into<Key>, v: Value) {
        *self.slot(key) = v;
    }
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.place(key).ok().map(|i| self.0.remove(i).1)
    }
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|e| &*e.0)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> + Clone {
        self.0.iter().map(|e| (&*e.0, &e.1))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(self, Null)
    }
    pub fn as_bool(&self) -> Option<bool> {
        if let Bool(b) = self { Some(*b) } else { None }
    }
    pub fn as_u64(&self) -> Option<u64> {
        if let Uint(n) = self { Some(*n) } else { None }
    }
    pub fn as_str(&self) -> Option<&str> {
        if let Text(s) = self { Some(s) } else { None }
    }
    pub fn as_array(&self) -> Option<&Vec<Value>> {
        if let Array(a) = self { Some(a) } else { None }
    }
    pub fn as_object(&self) -> Option<&Map> {
        if let Object(m) = self { Some(m) } else { None }
    }
    pub fn as_object_mut(&mut self) -> Option<&mut Map> {
        if let Object(m) = self { Some(m) } else { None }
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_object()?.get(key)
    }

    pub fn write(&self, out: &mut String) {
        self.render(out, None);
    }
    /// With two spaces for each level.
    pub fn pretty(&self) -> String {
        let mut out = String::new();
        self.render(&mut out, Some(0));
        out
    }
    fn render(&self, out: &mut String, level: Option<usize>) {
        let inner = level.map(|n| n + 1);
        let gap = |out: &mut String, level: Option<usize>| {
            if let Some(n) = level {
                out.push('\n');
                out.extend(std::iter::repeat_n("  ", n));
            }
        };
        match self {
            Null => out.push_str("null"),
            Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Uint(n) => write!(out, "{n}").unwrap(),
            Int(n) => write!(out, "{n}").unwrap(),
            Other(n) => out.push_str(n),
            Text(s) => quote(s, out),
            Array(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    gap(out, inner);
                    v.render(out, inner);
                }
                if !a.is_empty() {
                    gap(out, level);
                }
                out.push(']');
            }
            Object(m) => {
                out.push('{');
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    gap(out, inner);
                    quote(k, out);
                    out.push_str(if level.is_some() { ": " } else { ":" });
                    v.render(out, inner);
                }
                if !m.is_empty() {
                    gap(out, level);
                }
                out.push('}');
            }
        }
    }
}

pub fn quote(s: &str, out: &mut String) {
    out.push('"');
    let mut from = 0;
    for (i, c) in s.bytes().enumerate() {
        if c >= 32 && c != b'"' && c != b'\\' {
            continue;
        }
        out.push_str(&s[from..i]);
        from = i + 1;
        match c {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            8 => out.push_str("\\b"),
            12 => out.push_str("\\f"),
            _ => write!(out, "\\u{c:04x}").unwrap(),
        }
    }
    out.push_str(&s[from..]);
    out.push('"');
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut out = String::new();
        self.write(&mut out);
        f.write_str(&out)
    }
}

/// A missing key reads as null.
impl Index<&str> for Value {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        self.get(key).unwrap_or(&NULL)
    }
}
impl IndexMut<&'static str> for Value {
    fn index_mut(&mut self, key: &'static str) -> &mut Value {
        if self.is_null() {
            *self = Object(Map::new());
        }
        self.as_object_mut().expect("an object").slot(key)
    }
}
impl PartialEq<str> for Value {
    fn eq(&self, s: &str) -> bool {
        self.as_str() == Some(s)
    }
}
impl PartialEq<u64> for Value {
    fn eq(&self, n: &u64) -> bool {
        self.as_u64() == Some(*n)
    }
}

/// What `json!` accepts as a value.
pub trait Json {
    fn json(&self) -> Value;
}
impl Json for Value {
    fn json(&self) -> Value {
        self.clone()
    }
}
impl Json for bool {
    fn json(&self) -> Value {
        Bool(*self)
    }
}
impl Json for str {
    #[inline(never)]
    fn json(&self) -> Value {
        Text(self.to_owned())
    }
}
impl Json for String {
    fn json(&self) -> Value {
        self.as_str().json()
    }
}
impl Json for Cow<'_, str> {
    fn json(&self) -> Value {
        (**self).json()
    }
}
impl Json for i32 {
    fn json(&self) -> Value {
        u64::try_from(*self).map_or(Int((*self).into()), Uint)
    }
}
impl<T: Json + ?Sized> Json for &T {
    fn json(&self) -> Value {
        (**self).json()
    }
}
impl<T: Json> Json for Option<T> {
    fn json(&self) -> Value {
        self.as_ref().map_or(Null, Json::json)
    }
}
impl<T: Json> Json for [T] {
    fn json(&self) -> Value {
        Array(self.iter().map(Json::json).collect())
    }
}
impl<T: Json> Json for Vec<T> {
    fn json(&self) -> Value {
        self.as_slice().json()
    }
}
macro_rules! unsigned {
    ($($t:ty)*) => {$(
        impl Json for $t {
            fn json(&self) -> Value {
                Uint(*self as u64)
            }
        }
    )*};
}
unsigned!(u8 u16 u32 u64 usize);

/// Build a value from a literal with expressions inside.
macro_rules! json {
    (null) => { $crate::json::Value::Null };
    ([$($v:tt),* $(,)?]) => { $crate::json::Value::Array(vec![$($crate::json::json!($v)),*]) };
    ([$($v:expr),* $(,)?]) => {
        $crate::json::Value::Array(vec![$($crate::json::Json::json(&$v)),*])
    };
    ({$($t:tt)*}) => {{
        #[allow(unused_mut)]
        let mut m = $crate::json::Map::new();
        $crate::json::fields!(m $($t)*);
        $crate::json::Value::Object(m)
    }};
    ($v:expr) => { $crate::json::Json::json(&$v) };
}
macro_rules! fields {
    ($m:ident) => {};
    ($m:ident $k:literal: $v:tt $(, $($t:tt)*)?) => {
        $m.insert($k, $crate::json::json!($v));
        $crate::json::fields!($m $($($t)*)?);
    };
    ($m:ident $k:literal: $v:expr $(, $($t:tt)*)?) => {
        $m.insert($k, $crate::json::Json::json(&$v));
        $crate::json::fields!($m $($($t)*)?);
    };
}
pub(crate) use {fields, json};

pub struct Bad {
    what: &'static str,
    at: usize,
}
impl fmt::Display for Bad {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} at byte {}", self.what, self.at)
    }
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
}

pub fn parse(src: &str) -> Result<Value, Bad> {
    let mut p = Parser { src, pos: 0 };
    let v = p.value(0)?;
    match p.peek() {
        None => Ok(v),
        Some(_) => Err(p.bad("more text after the value")),
    }
}

/// One string with its quotes. Larp literals follow the same rules.
pub fn string(src: &str) -> Result<String, Bad> {
    let mut p = Parser { src, pos: 1 };
    p.string()
}

impl Parser<'_> {
    #[cold]
    #[inline(never)]
    fn bad(&self, what: &'static str) -> Bad {
        Bad { what, at: self.pos }
    }

    /// The next byte after white space, which stays.
    fn peek(&mut self) -> Option<u8> {
        let rest = &self.src.as_bytes()[self.pos..];
        self.pos += rest.iter().take_while(|c| b" \n\r\t".contains(c)).count();
        self.src.as_bytes().get(self.pos).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        let found = self.peek() == Some(c);
        self.pos += usize::from(found);
        found
    }

    fn value(&mut self, depth: u32) -> Result<Value, Bad> {
        if depth > 128 {
            return Err(self.bad("more than 128 levels"));
        }
        match self.peek() {
            Some(b'{') => {
                self.pos += 1;
                let mut m: Vec<(Key, Value)> = Vec::new();
                while !self.eat(b'}') {
                    if !m.is_empty() && !self.eat(b',') {
                        return Err(self.bad("expected ',' or '}'"));
                    }
                    if !self.eat(b'"') {
                        return Err(self.bad("expected a key"));
                    }
                    let key = self.string()?;
                    if !self.eat(b':') {
                        return Err(self.bad("expected ':'"));
                    }
                    m.push((Cow::Owned(key), self.value(depth + 1)?));
                }
                // The sort is stable. Of equal keys keep the last.
                crate::memory::sort_by(&mut m, |a, b| a.0.cmp(&b.0));
                m.reverse();
                m.dedup_by(|a, b| a.0 == b.0);
                m.reverse();
                Ok(Object(Map(m)))
            }
            Some(b'[') => {
                self.pos += 1;
                let mut a = Vec::new();
                while !self.eat(b']') {
                    if !a.is_empty() && !self.eat(b',') {
                        return Err(self.bad("expected ',' or ']'"));
                    }
                    a.push(self.value(depth + 1)?);
                }
                Ok(Array(a))
            }
            Some(b'"') => {
                self.pos += 1;
                self.string().map(Text)
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => {
                for (word, v) in [("null", Null), ("true", Bool(true)), ("false", Bool(false))] {
                    if self.src[self.pos..].starts_with(word) {
                        self.pos += word.len();
                        return Ok(v);
                    }
                }
                Err(self.bad("expected a value"))
            }
        }
    }

    fn digits(&mut self) -> Result<(), Bad> {
        let rest = &self.src.as_bytes()[self.pos..];
        let n = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        self.pos += n;
        if n == 0 {
            Err(self.bad("expected a digit"))
        } else {
            Ok(())
        }
    }

    fn number(&mut self) -> Result<Value, Bad> {
        let start = self.pos;
        let at = |p: &Self| p.src.as_bytes().get(p.pos).copied();
        self.pos += usize::from(at(self) == Some(b'-'));
        if at(self) == Some(b'0') {
            self.pos += 1;
        } else {
            self.digits()?;
        }
        if at(self) == Some(b'.') {
            self.pos += 1;
            self.digits()?;
        }
        if matches!(at(self), Some(b'e' | b'E')) {
            self.pos += 1;
            self.pos += usize::from(matches!(at(self), Some(b'+' | b'-')));
            self.digits()?;
        }
        let text = &self.src[start..self.pos];
        Ok(match (text.parse(), text.parse::<i64>()) {
            (Ok(n), _) => Uint(n),
            (_, Ok(n)) if n < 0 => Int(n),
            _ => Other(text.into()),
        })
    }

    fn hex(&mut self) -> Result<u32, Bad> {
        let n = self
            .src
            .get(self.pos..self.pos + 4)
            .filter(|s| s.bytes().all(|c| c.is_ascii_hexdigit()))
            .and_then(|s| u32::from_str_radix(s, 16).ok())
            .ok_or_else(|| self.bad("expected four hex digits"))?;
        self.pos += 4;
        Ok(n)
    }

    /// Starts after the opening quote and takes the closing one.
    fn string(&mut self) -> Result<String, Bad> {
        let mut out = String::new();
        loop {
            let rest = &self.src[self.pos..];
            let n = memchr::memchr2(b'"', b'\\', rest.as_bytes()).unwrap_or(rest.len());
            if let Some(i) = rest.bytes().take(n).position(|c| c < 32) {
                self.pos += i;
                return Err(self.bad("control character in a string"));
            }
            out.push_str(&rest[..n]);
            self.pos += n + 1;
            match rest.as_bytes().get(n) {
                Some(b'"') => return Ok(out),
                Some(_) => {}
                None => {
                    self.pos = self.src.len();
                    return Err(self.bad("unterminated string"));
                }
            }
            let c = self.src.as_bytes().get(self.pos).copied();
            self.pos += 1;
            out.push(match c {
                Some(c @ (b'"' | b'\\' | b'/')) => c.into(),
                Some(b'n') => '\n',
                Some(b'r') => '\r',
                Some(b't') => '\t',
                Some(b'b') => '\x08',
                Some(b'f') => '\x0c',
                Some(b'u') => {
                    let mut n = self.hex()?;
                    if (0xd800..0xdc00).contains(&n) && self.src[self.pos..].starts_with("\\u") {
                        self.pos += 2;
                        let low = self.hex()?;
                        // A second half outside its range leaves no character.
                        n = if (0xdc00..0xe000).contains(&low) {
                            0x10000 + ((n - 0xd800) << 10 | (low - 0xdc00))
                        } else {
                            n
                        };
                    }
                    char::from_u32(n).ok_or_else(|| self.bad("half of a surrogate pair"))?
                }
                _ => {
                    self.pos = self.pos.min(self.src.len()) - 1;
                    return Err(self.bad("unknown escape"));
                }
            });
        }
    }
}
