//! Values that are one of several scalars: a tag and as many words as the
//! largest of them needs.
use super::*;

pub const BOOL: u8 = 1;
pub const INT: u8 = 2;
pub const FLOAT: u8 = 4;
pub const STR: u8 = 8;
pub const BYTES: u8 = 16;
/// Ints take two words here. This never stands without INT.
pub const WIDE: u8 = 32;
pub const NUMBER: u8 = BOOL | INT | FLOAT | WIDE;
const KINDS: [u8; 5] = [INT, FLOAT, STR, BOOL, BYTES];

const F64: Ty = Ty::F(64);

/// The tag of a kind. Zero is an int, and only a float is odd.
fn tag(kind: u8) -> Src {
    Src::K(match kind & !WIDE {
        INT => 0,
        FLOAT => 1,
        BOOL => 2,
        STR => 4,
        _ => 6,
    })
}
/// The kinds in a mask, with the width of its ints.
fn kinds(m: u8) -> Vec<u8> {
    let wide = |k| if k == INT { INT | m & WIDE } else { k };
    let all = KINDS.iter().filter(|k| m & **k != 0);
    all.map(|k| wide(*k)).collect()
}
/// The same with all numbers together.
fn groups(m: u8) -> Vec<u8> {
    let all = [m & NUMBER, m & STR, m & BYTES];
    all.into_iter().filter(|g| *g != 0).collect()
}

/// Ways that meet again with a value of one type.
pub struct Ways {
    want: Option<T>,
    out: Vec<Reg>,
    end: u32,
    done: Vec<(u32, Value)>,
    found: bool,
    failed: Option<Error>,
}
type Each<'x, 'a> = &'x mut dyn FnMut(&mut Plain<'a>, &Value) -> Result<Value>;
type Both<'x, 'a> = &'x mut dyn FnMut(&mut Plain<'a>, &Value, &Value) -> Result<Value>;

impl<'a> Plain<'a> {
    /// The kinds of scalars that a type can be.
    pub fn mask(&self, t: T) -> u8 {
        match t {
            T::Bool => BOOL,
            T::Int => INT,
            T::Nat | T::Wide => INT | WIDE,
            T::Float => FLOAT,
            T::Str => STR,
            T::Bytes => BYTES,
            T::Mix(m) => m,
            _ => 0,
        }
    }
    pub fn numeric(&self, t: T) -> bool {
        let m = self.mask(t);
        m != 0 && m & !NUMBER == 0
    }
    /// The words behind the tag.
    pub fn width(m: u8) -> usize {
        1 + usize::from(m & (STR | BYTES | WIDE) != 0)
    }
    pub fn bits(&mut self, ty: Ty, a: Src) -> Src {
        if let Src::K(_) = a {
            return a;
        }
        let d = self.b.reg(ty);
        let op = Un::Bits;
        self.b.ops.push(Op::Un { op, ty, d, a });
        Src::R(d)
    }
    /// A value of a mixed type from one of its kinds.
    pub fn mixed(&mut self, v: &Value, to: u8, at: Span) -> Value {
        let n = Self::width(to);
        let (first, mut words) = match v.t {
            T::Mix(m) => {
                let mut w = v.p[1..].to_vec();
                if to & WIDE != 0 && m & (WIDE | INT) == INT {
                    // The upper half of an int, or the length of a text.
                    let high = self.b.bin(Bin::Shr, I64, w[0], Src::K(63));
                    let rest = w.get(1).copied();
                    let high = match rest {
                        Some(len) => {
                            let int = self.b.bin(Bin::Eq, U64, v.p[0], Src::K(0));
                            self.pick(int, high, len)
                        }
                        None => high,
                    };
                    w.truncate(1);
                    w.push(high);
                }
                (v.p[0], w)
            }
            t => {
                let m = self.mask(t);
                let words = match t {
                    T::Float => vec![self.bits(U64, v.p[0])],
                    T::Int | T::Nat | T::Wide if to & WIDE != 0 => self.coerce(v, T::Wide, at).p,
                    T::Nat | T::Wide => self.coerce(v, T::Int, at).p,
                    _ => v.p.clone(),
                };
                (tag(m), words)
            }
        };
        words.resize(n, Src::K(0));
        let mut p = vec![first];
        p.extend(words);
        Value { t: T::Mix(to), p }
    }
    /// The part of a mixed value with the kinds of a mask, without a check.
    pub fn part(&mut self, v: &Value, keep: u8) -> Value {
        let T::Mix(m) = v.t else { return v.clone() };
        let wide = if keep & INT != 0 { WIDE } else { 0 };
        let m = m & (keep | wide) & !(WIDE ^ wide);
        let w = &v.p[1..];
        let (t, p) = match m {
            BOOL => (T::Bool, vec![w[0]]),
            INT => (T::Int, vec![w[0]]),
            FLOAT => (T::Float, vec![self.bits(F64, w[0])]),
            STR => (T::Str, w.to_vec()),
            BYTES => (T::Bytes, w.to_vec()),
            _ if m == INT | WIDE => (T::Wide, w.to_vec()),
            _ => (T::Mix(m), v.p[..=Self::width(m)].to_vec()),
        };
        Value { t, p }
    }
    /// Go to a label unless the kind is one of a group.
    fn sort_out(&mut self, v: &Value, group: u8, to: u32) {
        let one = groups(group).len() == 1 && kinds(group).len() == 1;
        let (op, b) = match one {
            true => (Bin::Eq, tag(group)),
            false => (Bin::Lt, tag(STR)),
        };
        self.b.branch(op, U64, v.p[0], b, false, to);
    }
    /// A value that must be of some kinds. Others raise an exception.
    pub fn solo(&mut self, v: &Value, want: u8, code: &str, at: Span) -> Value {
        let T::Mix(m) = v.t else { return v.clone() };
        let (good, bad) = (kinds(m & want), kinds(m & !want & !WIDE));
        if good.is_empty() || bad.is_empty() {
            return v.clone();
        }
        let (op, a, b) = match (&good[..], &bad[..]) {
            ([one], _) => (Bin::Eq, v.p[0], tag(*one)),
            (_, [one]) => (Bin::Ne, v.p[0], tag(*one)),
            _ => {
                let set = good.iter().fold(0, |s, k| match tag(*k) {
                    Src::K(t) => s | 1 << t,
                    Src::R(_) => s,
                });
                let bit = self.b.bin(Bin::Shr, U64, Src::K(set), v.p[0]);
                let bit = self.b.bin(Bin::And, U64, bit, Src::K(1));
                (Bin::Ne, bit, Src::K(0))
            }
        };
        self.check(op, U64, a, b, code, at);
        self.part(v, want)
    }

    /// The number in a value that is an int or a bool.
    pub fn whole_of(v: &Value) -> Value {
        match v.t {
            T::Mix(m) if m & WIDE != 0 => Value::new(T::Wide, &v.p[1..3]),
            T::Mix(_) => Value::new(T::Int, &v.p[1..2]),
            T::Bool => Value::new(T::Int, &v.p),
            _ => v.clone(),
        }
    }

    /// Go to a label unless a value is a float.
    pub fn float_or(&mut self, v: &Value, to: u32) {
        if let T::Mix(_) = v.t {
            self.sort_out(v, FLOAT, to);
        }
    }

    // Ways through the kinds.
    pub fn ways(&mut self, want: Option<T>) -> Ways {
        Ways {
            want,
            out: want.map(|t| self.fresh(t)).unwrap_or_default(),
            end: self.b.label(),
            done: Vec::new(),
            found: false,
            failed: None,
        }
    }
    /// One way. What can never work for its types raises an exception there.
    pub fn way(
        &mut self,
        w: &mut Ways,
        code: &str,
        at: Span,
        f: &mut dyn FnMut(&mut Self) -> Result<Value>,
    ) -> Result<()> {
        let (ops, cold, errors) = (self.b.ops.len(), self.cold.len(), self.errors.len());
        match f(self) {
            Ok(v) => {
                w.found = true;
                if let Some(t) = w.want {
                    let v = self.coerce(&v, t, at);
                    self.hold(&w.out, &v);
                    self.b.jump(w.end);
                } else {
                    let to = self.b.label();
                    self.b.jump(to);
                    w.done.push((to, v));
                }
            }
            Err(e) if e.code == "E_TYPE" => {
                self.b.ops.truncate(ops);
                self.cold.truncate(cold);
                self.errors.truncate(errors);
                self.check(Bin::Ne, U64, Src::K(0), Src::K(0), code, at);
                w.failed.get_or_insert(e);
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }
    pub fn joined(&mut self, mut w: Ways, at: Span) -> Result<Value> {
        if let (false, Some(e)) = (w.found, w.failed) {
            return Err(e);
        }
        if let [(to, v)] = &w.done[..] {
            self.b.mark(*to);
            return Ok(v.clone());
        }
        let t = match w.want {
            Some(t) => t,
            None => {
                let mut t = T::Any;
                for (_, v) in &w.done {
                    t = self.union(t, v.t).ok_or_else(|| {
                        let (a, b) = (self.show(t), self.show(v.t));
                        at.err(
                            "E_PLAIN",
                            format!("this is {a} or {b}, test the type first"),
                        )
                    })?;
                }
                w.out = self.fresh(t);
                t
            }
        };
        for (to, v) in std::mem::take(&mut w.done) {
            self.b.mark(to);
            let v = self.coerce(&v, t, at);
            self.hold(&w.out, &v);
            self.b.jump(w.end);
        }
        self.b.mark(w.end);
        let p = w.out.into_iter().map(Src::R).collect();
        Ok(Value { t, p })
    }
    /// The type for values of two types, if they are scalars.
    fn union(&mut self, a: T, b: T) -> Option<T> {
        match (a, b) {
            _ if a == b => Some(a),
            (T::Any, t) | (t, T::Any) => Some(t),
            _ if self.mask(a) == 0 || self.mask(b) == 0 => None,
            _ => {
                let changed = self.changed;
                let c = self.cell(a);
                self.join(c, b);
                self.changed = changed;
                Some(self.of(c))
            }
        }
    }
    fn through(
        &mut self,
        v: &Value,
        parts: Vec<u8>,
        want: Option<T>,
        code: &str,
        at: Span,
        f: Each<'_, 'a>,
    ) -> Result<Value> {
        if parts.len() < 2 {
            return f(self, v);
        }
        let mut w = self.ways(want);
        for (i, g) in parts.iter().enumerate() {
            let next = self.b.label();
            if i + 1 < parts.len() {
                self.sort_out(v, *g, next);
            }
            self.way(&mut w, code, at, &mut |p| {
                let x = p.part(v, *g);
                f(p, &x)
            })?;
            self.b.mark(next);
        }
        self.joined(w, at)
    }
    /// Run code for each kind that a value can have.
    pub fn cases(
        &mut self,
        v: &Value,
        want: Option<T>,
        code: &str,
        at: Span,
        f: Each<'_, 'a>,
    ) -> Result<Value> {
        let all = match v.t {
            T::Mix(m) => kinds(m),
            _ => Vec::new(),
        };
        self.through(v, all, want, code, at, f)
    }
    /// Run code for each pair of groups, where numbers stay together.
    pub fn pairs(
        &mut self,
        a: &Value,
        b: &Value,
        want: Option<T>,
        at: Span,
        f: Both<'_, 'a>,
    ) -> Result<Value> {
        let of = |v: &Value| match v.t {
            T::Mix(m) => groups(m),
            _ => Vec::new(),
        };
        let (left, right) = (of(a), of(b));
        self.through(a, left, want, "R_TYPE", at, &mut |p, x| {
            p.through(b, right.clone(), want, "R_TYPE", at, &mut |p, y| f(p, x, y))
        })
    }
    /// Run code for two numbers, once as ints and once as floats.
    pub fn numbers(
        &mut self,
        a: &Value,
        b: &Value,
        want: Option<T>,
        at: Span,
        f: Both<'_, 'a>,
    ) -> Result<Value> {
        let (m, n) = (self.mask(a.t), self.mask(b.t));
        if m == FLOAT || n == FLOAT {
            let (x, y) = (self.coerce(a, T::Float, at), self.coerce(b, T::Float, at));
            return f(self, &x, &y);
        }
        let (x, y) = (Self::whole_of(a), Self::whole_of(b));
        let odd = match (m & FLOAT != 0, n & FLOAT != 0) {
            (false, false) => return f(self, &x, &y),
            (true, false) => a.p[0],
            (false, true) => b.p[0],
            _ => self.b.bin(Bin::Or, U64, a.p[0], b.p[0]),
        };
        let odd = if (m | n) & BOOL != 0 {
            self.b.bin(Bin::And, U64, odd, Src::K(1))
        } else {
            odd
        };
        let mut w = self.ways(want);
        let other = self.b.label();
        self.b.branch(Bin::Eq, U64, odd, Src::K(0), false, other);
        self.way(&mut w, "R_TYPE", at, &mut |p| f(p, &x, &y))?;
        self.b.mark(other);
        self.way(&mut w, "R_TYPE", at, &mut |p| {
            let (x, y) = (p.coerce(a, T::Float, at), p.coerce(b, T::Float, at));
            f(p, &x, &y)
        })?;
        self.joined(w, at)
    }
    /// Run code for two numbers that are not rounded to a common kind.
    fn compared(
        &mut self,
        a: &Value,
        b: &Value,
        want: Option<T>,
        at: Span,
        f: Both<'_, 'a>,
    ) -> Result<Value> {
        if (self.mask(a.t) | self.mask(b.t)) & FLOAT == 0 {
            return self.numbers(a, b, want, at, f);
        }
        self.cases(a, want, "R_TYPE", at, &mut |p, x| {
            p.cases(b, want, "R_TYPE", at, &mut |p, y| f(p, x, y))
        })
    }

    // Operations.
    pub fn mixed_float(&mut self, v: &Value, at: Span) -> Value {
        let v = self.solo(v, NUMBER, "R_TYPE", at);
        let r = self.cases(&v, Some(T::Float), "R_TYPE", at, &mut |p, x| {
            Ok(p.coerce(x, T::Float, at))
        });
        r.unwrap_or_else(|_| Value::new(T::Float, &[Src::K(0)]))
    }
    pub fn mixed_arith(
        &mut self,
        op: &str,
        a: &Value,
        b: &Value,
        at: Span,
        n: &Node<'a>,
    ) -> Result<Value> {
        if !self.numeric(a.t) || !self.numeric(b.t) {
            return self.pairs(a, b, None, at, &mut |p, x, y| {
                if p.numeric(x.t) && p.numeric(y.t) {
                    return p.arith(op, x, y, at, n);
                }
                p.cases(x, None, "R_TYPE", at, &mut |p, x| {
                    p.cases(y, None, "R_TYPE", at, &mut |p, y| p.arith(op, x, y, at, n))
                })
            });
        }
        let want = match op {
            "/" => Some(T::Float),
            "+" | "-" | "*" | "//" | "%" if !self.wide => Some(T::Mix(INT | FLOAT)),
            "+" | "-" | "*" | "//" | "%" => None,
            _ => {
                let whole = |p: &mut Self, v: &Value| match op {
                    "**" => v.clone(),
                    _ => p.solo(v, BOOL | INT, "R_TYPE", at),
                };
                let (a, b) = (whole(self, a), whole(self, b));
                return self.cases(&a, None, "R_TYPE", at, &mut |p, x| {
                    p.cases(&b, None, "R_TYPE", at, &mut |p, y| p.arith(op, x, y, at, n))
                });
            }
        };
        let wide = (self.mask(a.t) | self.mask(b.t)) & WIDE;
        let want = want.filter(|t| wide == 0 || *t == T::Float);
        let want = match (a.t, b.t) {
            (T::Float, _) | (_, T::Float) => Some(T::Float),
            _ => want,
        };
        self.numbers(a, b, want, at, &mut |p, x, y| p.arith(op, x, y, at, n))
    }
    pub fn mixed_compare(&mut self, op: &str, a: &Value, b: &Value, at: Span) -> Result<Value> {
        let want = Some(T::Bool);
        self.pairs(a, b, want, at, &mut |p, x, y| {
            let mut f = |p: &mut Self, x: &Value, y: &Value| {
                let t = p.compare(op, x, y, at)?;
                Ok(p.bool(t))
            };
            p.ordered(x, y, want, at, &mut f)
        })
    }
    /// Run code for two values that have an order, if their groups have one.
    pub fn ordered(
        &mut self,
        a: &Value,
        b: &Value,
        want: Option<T>,
        at: Span,
        f: Both<'_, 'a>,
    ) -> Result<Value> {
        if self.numeric(a.t) && self.numeric(b.t) {
            return self.compared(a, b, want, at, f);
        }
        if self.mask(a.t) & self.mask(b.t) == 0 {
            return self.no_order(a, b, at);
        }
        f(self, a, b)
    }
    /// Values of different kinds are never equal, but numbers can be.
    pub fn mixed_equal(&mut self, a: &Value, b: &Value, at: Span) -> Result<Src> {
        let (m, n) = (self.mask(a.t), self.mask(b.t));
        let (d, end) = (self.b.reg(Ty::Bool), self.b.label());
        self.b.set(d, Src::K(0));
        for g in [NUMBER, STR, BYTES] {
            if m & g == 0 || n & g == 0 {
                continue;
            }
            let next = self.b.label();
            for v in [a, b] {
                if groups(self.mask(v.t)).len() > 1 {
                    self.sort_out(v, self.mask(v.t) & g, next);
                }
            }
            let (x, y) = (self.part(a, g), self.part(b, g));
            let mut f = |p: &mut Self, x: &Value, y: &Value| {
                let t = p.equal(x, y, at)?;
                Ok(p.bool(t))
            };
            let r = if g == NUMBER {
                self.compared(&x, &y, Some(T::Bool), at, &mut f)?
            } else {
                f(self, &x, &y)?
            };
            self.b.set(d, r.p[0]);
            self.b.jump(end);
            self.b.mark(next);
        }
        self.b.mark(end);
        Ok(Src::R(d))
    }
    /// A key for a container of mixed keys. A number keeps its value there, but
    /// not always its kind.
    pub fn mixed_key(&mut self, v: &Value, n: u8, at: Span) -> (Value, Src) {
        let m = self.mask(v.t) & !WIDE;
        let to = match m {
            _ if m & n != 0 => T::Mix(n),
            BOOL | FLOAT if n & INT != 0 => T::Int,
            BOOL | INT if n & FLOAT != 0 => T::Float,
            INT | FLOAT if n & BOOL != 0 => T::Bool,
            _ => return (self.zero(T::Mix(n)), Src::K(0)),
        };
        if let T::Mix(_) = to {
            return (self.coerce(v, to, at), Src::K(1));
        }
        match self.fit(v, to, at) {
            Some((x, ok)) => (self.coerce(&x, T::Mix(n), at), ok),
            None => (self.zero(T::Mix(n)), Src::K(0)),
        }
    }
    /// A mixed value as a key of another type, and whether it has one.
    pub fn plain_key(&mut self, v: &Value, to: T, at: Span) -> Option<(Value, Src)> {
        let (out, ok, end) = (self.fresh(to), self.b.reg(Ty::Bool), self.b.label());
        for k in kinds(self.mask(v.t)) {
            let next = self.b.label();
            self.sort_out(v, k, next);
            let x = self.part(v, k);
            if let Some((x, good)) = self.fit(&x, to, at) {
                self.hold(&out, &x);
                self.b.set(ok, good);
                self.b.jump(end);
            }
            self.b.mark(next);
        }
        let zero = self.zero(to);
        self.hold(&out, &zero);
        self.b.set(ok, Src::K(0));
        self.b.mark(end);
        let p = out.into_iter().map(Src::R).collect();
        Some((Value { t: to, p }, Src::R(ok)))
    }
    pub fn mixed_hash(&mut self, v: &Value, at: Span) -> Result<Src> {
        let r = self.cases(v, Some(T::Int), "R_TYPE", at, &mut |p, x| {
            Ok(Value::new(T::Int, &[p.hash(x, at)?]))
        })?;
        Ok(r.p[0])
    }
    /// Whether a value is of one of the kinds.
    pub fn is_kind(&mut self, v: &Value, want: u8) -> Src {
        let T::Mix(m) = v.t else {
            return Src::K((self.mask(v.t) & want & !WIDE != 0).into());
        };
        let d = self.b.reg(Ty::Bool);
        let end = self.b.label();
        self.b.set(d, Src::K(1));
        for k in kinds(m & want) {
            self.b.branch(Bin::Eq, U64, v.p[0], tag(k), true, end);
        }
        self.b.set(d, Src::K(0));
        self.b.mark(end);
        Src::R(d)
    }
}
