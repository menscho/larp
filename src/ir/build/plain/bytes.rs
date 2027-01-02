//! Bytearrays. They are lists whose elements are bytes, so most of what a list
//! can do needs nothing here.
use super::*;

/// Methods of bytes that leave a bytearray as it is.
const READS: [&str; 9] = [
    "decode",
    "hex",
    "find",
    "rfind",
    "startswith",
    "endswith",
    "isdigit",
    "isalpha",
    "isalnum",
];

impl<'a> Plain<'a> {
    pub fn is_array(&self, v: &Value) -> bool {
        matches!(v.t, T::List(c) if self.array(c))
    }
    /// A new bytearray for a position in the source.
    pub fn new_array(&mut self, n: &Node<'a>, name: &'a str) -> Value {
        let t = self.array_type(n, name);
        self.empty(t, 0)
    }
    pub fn array_type(&mut self, n: &Node<'a>, name: &'a str) -> T {
        let c = self.cell_at(n, name);
        self.arrays.insert(c);
        self.join_small(c, T::Int);
        T::List(c)
    }
    /// The bytes of a value. Those of a bytearray are not copied.
    pub fn view(&mut self, v: &Value, at: Span) -> Result<Value> {
        let v = self.unwrap(v, at);
        match v.t {
            T::Bytes => return Ok(v),
            T::Any => return Ok(self.zero(T::Bytes)),
            T::Str => return self.wrong(at, "bytes or a list of int", v.t),
            _ => {}
        }
        let list = self.list_of(&v, at)?;
        let T::List(c) = list.t else { unreachable!() };
        match self.of(c) {
            T::Int if self.thin(c) => {
                let p = self.load_word(U64, list.p[0], Src::K(0));
                let n = self.length(&list);
                Ok(Value::new(T::Bytes, &[p, n]))
            }
            T::Int | T::Nat | T::Wide | T::Bool | T::Any => {
                let r = self.lib("_bytes", &[list], at)?;
                let [p, n] = r.p[..] else {
                    return Ok(self.zero(T::Bytes));
                };
                self.check(Bin::Ne, U64, p, Src::K(0), "R_VALUE", at);
                Ok(Value::new(T::Bytes, &[p, n]))
            }
            _ => self.wrong(at, "a list of int", v.t),
        }
    }
    /// The same bytes at another place, which nothing changes.
    pub fn frozen(&mut self, v: &Value, at: Span) -> Result<Value> {
        let from = self.view(v, at)?;
        if !matches!(v.t, T::List(c) | T::Row(c) if self.thin(c)) {
            return Ok(from);
        }
        let p = self.alloc(from.p[1]);
        self.b.host(Host::Copy, &[from.p[0], from.p[1], p], []);
        Ok(Value::new(T::Bytes, &[p, from.p[1]]))
    }
    /// So many zeros.
    pub fn blank_bytes(&mut self, n: &Value, at: Span) -> Result<Value> {
        let n = self.as_int(n, at)?.p[0];
        self.check(Bin::Ge, I64, n, Src::K(0), "R_VALUE", at);
        let p = self.alloc(n);
        self.b.host(Host::Zero, &[p, n], []);
        Ok(Value::new(T::Bytes, &[p, n]))
    }
    /// What a bytearray can be made of.
    pub fn bytes_from(&mut self, x: &'a Node<'a>) -> Result<Value> {
        let v = self.load_at(x)?;
        match v.t {
            T::Int | T::Nat | T::Bool => self.blank_bytes(&v, x.span),
            _ => self.view(&v, x.span),
        }
    }
    /// A source of elements for a list, as a list that is only read.
    pub fn supply(&mut self, c: Cell, v: &Value, at: Span) -> Result<Value> {
        if !self.array(c) {
            let list = self.list_of(v, at)?;
            if let T::List(from) = list.t {
                self.pour(c, from, at)?;
            }
            return Ok(list);
        }
        if self.is_array(v) {
            return Ok(v.clone());
        }
        let v = self.view(v, at)?;
        let head = self.alloc(Src::K(32));
        for (i, x) in [v.p[0], v.p[1], v.p[1], Src::K(0)].into_iter().enumerate() {
            self.store_word(head, i as u64, x);
        }
        Ok(Value::new(T::List(c), &[head]))
    }
    /// Whether one is a bytearray and both hold bytes.
    pub fn bytes_pair(&self, a: &Value, b: &Value) -> bool {
        let (x, y) = (self.is_array(a), self.is_array(b));
        x && (y || b.t == T::Bytes) || y && a.t == T::Bytes
    }
    pub fn both_bytes(&mut self, a: &Value, b: &Value, at: Span) -> Result<Option<[Value; 2]>> {
        if !self.bytes_pair(a, b) {
            return Ok(None);
        }
        Ok(Some([self.view(a, at)?, self.view(b, at)?]))
    }
    /// What bytes know and lists do not.
    pub fn array_method(
        &mut self,
        v: &Value,
        name: &str,
        args: &[&'a Node<'a>],
    ) -> Result<Option<Value>> {
        let bytes = matches!(args, [x, ..] if matches!(x.call(), Ok(("bytes", _))));
        Ok(match name {
            "decode" => Some(self.frozen(v, Span::default())?),
            "count" | "index" if bytes => Some(self.view(v, Span::default())?),
            _ if READS.contains(&name) => Some(self.view(v, Span::default())?),
            _ => None,
        })
    }
}
