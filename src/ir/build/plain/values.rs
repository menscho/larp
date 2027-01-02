//! Expressions, conversions and containers.
use super::*;

/// A comparison that is not a register yet.
pub type Test = (Bin, Ty, Src, Src);

const F64: Ty = Ty::F(64);
const BYTE: Ty = Ty::U(8);

impl<'a> Plain<'a> {
    pub fn load_word(&mut self, ty: Ty, base: Src, i: Src) -> Src {
        let d = self.b.reg(ty);
        let ty = if ty.float() { ty } else { U64 };
        self.b.ops.push(Op::Load { ty, d, base, i });
        Src::R(d)
    }
    pub fn store_word(&mut self, base: Src, i: u64, v: Src) {
        self.b.store(U64, base, Src::K(i), v);
    }
    pub fn literal(&mut self, text: &str) -> Value {
        let t = self.b.text(text.as_bytes());
        if let (1, Src::R(r)) = (text.len(), t.base) {
            self.singles.insert(r, text.as_bytes()[0]);
        }
        Value::new(T::Str, &[t.base, t.len])
    }
    pub fn int(v: i64) -> Value {
        Value::new(T::Int, &[Src::K(v as u64)])
    }
    fn any(&self) -> Value {
        Value::new(T::Any, &[Src::K(0)])
    }
    pub fn bool(&mut self, t: Test) -> Value {
        let (op, ty, a, b) = t;
        if (op, ty, b) == (Bin::Ne, Ty::Bool, Src::K(0)) {
            return Value::new(T::Bool, &[a]);
        }
        let v = self.b.bin(op, ty, a, b);
        Value::new(T::Bool, &[v])
    }

    /// Change the representation of a value to that of a wider type.
    pub fn coerce(&mut self, v: &Value, to: T, at: Span) -> Value {
        use T::*;
        let p = match (v.t, to) {
            (Any, _) => return self.zero(to),
            (a, b) if a == b => return v.clone(),
            (_, Any) => return self.any(),
            (Int | Bool, Float) => vec![self.b.convert(I64, F64, v.p[0])],
            (Nat, Float) => vec![self.b.convert(U64, F64, v.p[0])],
            (Wide, Float) => {
                let half = self.halves(v);
                self.lib("_wide_float", &half, at)
                    .map_or(vec![Src::K(0)], |v| v.p)
            }
            (Int | Nat | Bool, Wide) => self.broad(v).to_vec(),
            (Wide, Int) => {
                let sign = self.b.bin(Bin::Shr, I64, v.p[0], Src::K(63));
                self.limit(Bin::Eq, I64, v.p[1], sign, "R_OVERFLOW", at);
                vec![v.p[0]]
            }
            (Wide, Nat) => {
                self.limit(Bin::Eq, I64, v.p[1], Src::K(0), "R_OVERFLOW", at);
                vec![v.p[0]]
            }
            (Int, Nat) | (Nat, Int) => {
                self.limit(Bin::Ge, I64, v.p[0], Src::K(0), "R_OVERFLOW", at);
                v.p.clone()
            }
            (Mix(_), Mix(m)) => return self.mixed(v, m, at),
            (_, Mix(m)) if self.mask(v.t) != 0 => return self.mixed(v, m, at),
            (Mix(_), Float) => return self.mixed_float(v, at),
            (Mix(_), Int | Nat | Wide) => {
                let v = self.solo(v, mix::BOOL | mix::INT, "R_TYPE", at);
                return self.coerce(&Self::whole_of(&v), to, at);
            }
            (Mix(_), Bool | Str | Bytes) => return self.solo(v, self.mask(to), "R_TYPE", at),
            (None, Opt(_)) => return self.zero(to),
            (Opt(_), Opt(b)) => {
                let inner = self.inside(v);
                let mut p = vec![v.p[0]];
                let to = self.of(b);
                // The value behind an absent tag is zero, which every check lets pass.
                p.extend(self.coerce(&inner, to, at).p);
                p
            }
            (_, Opt(b)) => {
                let mut p = vec![Src::K(1)];
                let to = self.of(b);
                p.extend(self.coerce(v, to, at).p);
                p
            }
            (Opt(_), _) => {
                let inner = self.unwrap(v, at);
                return self.coerce(&inner, to, at);
            }
            (Tuple(_), Row(c)) => {
                return self.as_row(v, c, at);
            }
            (Tuple(_), Tuple(_)) => {
                let (from, types) = (self.elements(v.t), self.elements(to));
                let (mut p, mut k) = (Vec::new(), 0);
                for (t, to) in from.into_iter().zip(types) {
                    let n = self.parts(t).len();
                    let part = Value::new(t, v.p.get(k..k + n).unwrap_or_default());
                    k += n;
                    if part.p.len() == n {
                        p.extend(self.coerce(&part, to, at).p);
                    }
                }
                p
            }
            (a, b) => {
                // A step before must have joined the types. Zero is blank for all.
                if !self.same_shape(a, b) && v.p.iter().any(|p| *p != Src::K(0)) {
                    let text = format!("{} and {} have no common type", self.show(a), self.show(b));
                    self.errors.push(at.err("E_TYPE", text));
                }
                v.p.clone()
            }
        };
        let n = self.parts(to).len();
        if p.len() != n {
            return self.zero(to);
        }
        Value { t: to, p }
    }
    fn same_shape(&self, a: T, b: T) -> bool {
        let same = |a, b| self.root(a) == self.root(b);
        match (a, b) {
            (T::Bool, T::Int) => true,
            (T::List(a), T::List(b)) | (T::Set(a), T::Set(b)) | (T::Row(a), T::Row(b)) => {
                same(a, b)
            }
            (T::Dict(a, b, _), T::Dict(c, d, _)) => same(a, c) && same(b, d),
            (T::Fixed(a), T::Fixed(b)) => {
                let (a, b) = (&self.tuples[a as usize], &self.tuples[b as usize]);
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(*a, *b))
            }
            _ => false,
        }
    }
    fn as_row(&mut self, v: &Value, c: Cell, at: Span) -> Value {
        let list = self.empty(T::List(c), v.p.len() as u64);
        let mut i = 0;
        for t in self.elements(v.t) {
            let n = self.parts(t).len();
            let x = Value::new(t, &cut(v, i, n));
            i += n;
            if let Err(e) = self.append(&list, &x, at) {
                self.errors.push(e);
            }
        }
        Value {
            t: T::Row(c),
            p: list.p,
        }
    }
    /// The values of a list with a type for each one, as a tuple.
    pub fn peek(&mut self, v: &Value) -> Value {
        let T::Fixed(id) = v.t else { return v.clone() };
        let t = T::Tuple(id);
        let types = self.parts(t);
        let p = self.fetch(v.p[0], 0, types);
        Value { t, p }
    }
    fn fetch(&mut self, base: Src, first: usize, types: Vec<Ty>) -> Vec<Src> {
        let mut p = Vec::new();
        for (k, ty) in types.into_iter().enumerate() {
            let (d, i) = (self.b.reg(ty), Src::K((first + k) as u64));
            let ty = Self::stored(ty);
            self.b.ops.push(Op::Load { ty, d, base, i });
            p.push(Src::R(d));
        }
        p
    }
    pub fn fill(&mut self, list: &Value, first: usize, v: &Value) {
        let types = self.parts(v.t);
        for (k, (s, ty)) in v.p.iter().zip(types).enumerate() {
            let at = Src::K((first + k) as u64);
            self.b.store(Self::stored(ty), list.p[0], at, *s);
        }
    }
    /// The type and the place of one value in such a list.
    fn slot(&self, list: T, i: Src, at: Span) -> Result<(usize, T, usize)> {
        let types = self.elements(list);
        let Src::K(k) = i else {
            let text =
                "the values of this list have no common type, so its index must be a constant";
            return Err(at.err("E_TYPE", text));
        };
        let k = k as i64;
        let k = if k < 0 { k + types.len() as i64 } else { k };
        let Some(t) = usize::try_from(k).ok().and_then(|k| types.get(k)) else {
            return Err(at.err("E_BOUNDS", format!("{} has no value {k}", self.show(list))));
        };
        let first = types[..k as usize].iter().map(|t| self.parts(*t).len());
        Ok((k as usize, *t, first.sum()))
    }
    /// What is behind the tag of a value that can be None.
    pub fn inside(&self, v: &Value) -> Value {
        let T::Opt(c) = v.t else { return v.clone() };
        let t = self.of(c);
        Value::new(t, &cut(v, 1, self.parts(t).len()))
    }
    /// The value inside an optional one. None traps.
    pub fn unwrap(&mut self, v: &Value, at: Span) -> Value {
        if v.t == T::None {
            self.check(Bin::Ne, I64, Src::K(0), Src::K(0), "R_NONE", at);
            return self.any();
        }
        let T::Opt(_) = v.t else { return v.clone() };
        self.check(Bin::Ne, Ty::Bool, v.p[0], Src::K(0), "R_NONE", at);
        self.inside(v)
    }
    pub fn load_at(&mut self, n: &'a Node<'a>) -> Result<Value> {
        let v = self.expr(n)?;
        Ok(self.unwrap(&v, n.span))
    }
    pub fn wrong<X>(&self, at: Span, want: &str, t: T) -> Result<X> {
        Err(at.err("E_TYPE", format!("expected {want}, found {}", self.show(t))))
    }
    /// An integer operand.
    pub fn whole(&mut self, n: &'a Node<'a>) -> Result<Value> {
        let v = self.load_at(n)?;
        self.as_int(&v, n.span)
    }
    pub fn as_int(&mut self, v: &Value, at: Span) -> Result<Value> {
        match v.t {
            T::Int => Ok(v.clone()),
            T::Bool | T::Any => Ok(Value::new(T::Int, &v.p)),
            T::Nat | T::Wide | T::Opt(_) => Ok(self.coerce(v, T::Int, at)),
            T::Mix(m) if m & (mix::BOOL | mix::INT) != 0 => Ok(self.coerce(v, T::Int, at)),
            t => self.wrong(at, "int", t),
        }
    }

    /// An integer that is known while compiling. It can exceed 64 bits.
    pub fn constant(&self, n: &Node) -> Option<i128> {
        if let Ok(s) = n.atom() {
            return if s.as_bytes()[0].is_ascii_digit() {
                integer(s)
            } else if self.library_code() {
                None
            } else {
                self.fixed.get(s).copied().filter(|_| self.assigned(s))
            };
        }
        let (op, args) = n.call().ok()?;
        let v = |i: usize| self.constant(args.get(i)?);
        let r = match (op, args.len()) {
            ("neg", 1) => v(0)?.checked_neg()?,
            ("**", 2) => v(0)?.checked_pow(u32::try_from(v(1)?).ok()?)?,
            ("<<", 2) => {
                let (a, b) = (v(0)?, v(1)?);
                let by = (0..127).contains(&b).then(|| 1i128 << b)?;
                a.checked_mul(by)?
            }
            ("+", 2) => v(0)?.checked_add(v(1)?)?,
            ("-", 2) => v(0)?.checked_sub(v(1)?)?,
            ("*", 2) => v(0)?.checked_mul(v(1)?)?,
            _ => return None,
        };
        Some(r)
    }
    fn number(&self, v: i128, at: Span) -> Result<Value> {
        if let Ok(v) = i64::try_from(v) {
            return Ok(Self::int(v));
        }
        if let Ok(v) = u64::try_from(v) {
            return Ok(Value::new(T::Nat, &[Src::K(v)]));
        }
        if self.library_code() {
            return Err(at.err("E_NUMBER", "this number is too large"));
        }
        let half = [v as u64, (v >> 64) as u64].map(Src::K);
        Ok(Value::new(T::Wide, &half))
    }

    pub fn expr(&mut self, n: &'a Node<'a>) -> Result<Value> {
        let span = n.span;
        let (op, args) = match &n.form {
            Form::Text(s) => return Ok(self.literal(s)),
            Form::Atom(s) => return self.atom(s, span),
            Form::List(_) => n.call()?,
        };
        if matches!(op, "neg" | "**" | "<<" | "+" | "-" | "*")
            && let Some(v) = self.constant(n)
        {
            return self.number(v, span);
        }
        match (op, args) {
            ("bytes", [text]) => {
                let Form::Text(s) = &text.form else {
                    unreachable!()
                };
                let bytes: Vec<u8> = s.chars().map(|c| c as u8).collect();
                let t = self.b.text(&bytes);
                Ok(Value::new(T::Bytes, &[t.base, t.len]))
            }
            ("fstring", parts) => self.fstring(parts, span),
            ("tuple", items) => {
                let mut all = Vec::new();
                for x in items {
                    if matches!(x.call(), Ok(("*", [_]))) {
                        return self.plain(x, "a tuple has a fixed number of values, use a list");
                    }
                    let v = self.expr(x)?;
                    all.push(self.keep(&v));
                }
                Ok(self.pack(n, &all))
            }
            ("list", items) if self.unlike.contains(&(std::ptr::from_ref(n) as usize)) => {
                let mut all = Vec::new();
                for x in items {
                    let v = self.expr(x)?;
                    all.push(self.keep(&v));
                }
                let v = self.pack(n, &all);
                let T::Tuple(id) = v.t else { return Ok(v) };
                let p = self.alloc(Src::K(8 * v.p.len() as u64));
                let list = Value::new(T::Fixed(id), &[p]);
                self.fill(&list, 0, &v);
                Ok(list)
            }
            ("list" | "set", items) => {
                let c = self.cell_at(n, "");
                let t = if op == "list" { T::List(c) } else { T::Set(c) };
                let list = self.empty(t, items.len() as u64);
                let (mut open, mut known) = (false, false);
                for x in items {
                    if let Ok(("*", [source])) = x.call() {
                        self.each(source, &mut |p, v| p.add(&list, v, span))?;
                    } else {
                        let v = self.expr(x)?;
                        open |= v.t == T::Any;
                        known |= self.mask(v.t) == 0 && v.t != T::Any;
                        if op == "list" && !self.agree(self.of(c), v.t, false, 0) {
                            self.unlike.insert(std::ptr::from_ref(n) as usize);
                        }
                        self.add(&list, &v, x.span)?;
                    }
                }
                if op == "list" && open && known && self.round < 8 {
                    // The open types decide whether this is a list at all.
                    self.changed = true;
                    return Ok(self.any());
                }
                Ok(list)
            }
            ("dict", items) => {
                let (k, v) = (self.cell_at(n, "key"), self.cell_at(n, "value"));
                let d = self.empty(T::Dict(k, v, 0), 0);
                for x in items {
                    let [key, value] = x.list()? else {
                        return self.plain(x, "** is not supported, use update");
                    };
                    let key = self.expr(key)?;
                    let value = self.expr(value)?;
                    self.set_item(&d, &key, &value, x.span)?;
                }
                Ok(d)
            }
            ("listcomp" | "gen", [x, clauses @ ..]) => {
                let c = self.cell_at(n, "");
                let list = self.empty(T::List(c), 0);
                self.clauses(clauses, &mut |p| {
                    let v = p.expr(x)?;
                    p.add(&list, &v, x.span)
                })?;
                Ok(list)
            }
            ("setcomp", [x, clauses @ ..]) => {
                let c = self.cell_at(n, "");
                let set = self.empty(T::Set(c), 0);
                self.clauses(clauses, &mut |p| {
                    let v = p.expr(x)?;
                    p.add(&set, &v, x.span)
                })?;
                Ok(set)
            }
            ("dictcomp", [pair, clauses @ ..]) => {
                let (k, v) = (self.cell_at(n, "key"), self.cell_at(n, "value"));
                let d = self.empty(T::Dict(k, v, 0), 0);
                let pair = pair.list()?;
                self.clauses(clauses, &mut |p| {
                    let key = p.expr(&pair[0])?;
                    let value = p.expr(&pair[1])?;
                    p.set_item(&d, &key, &value, span)
                })?;
                Ok(d)
            }
            ("and" | "or", items) => self.either(n, op == "or", items),
            ("not", _)
            | ("==" | "!=" | "<" | "<=" | ">" | ">=", _)
            | ("compare", _)
            | ("in" | "not_in" | "is" | "is_not", _) => {
                if let (
                    "==" | "!=" | "<" | "<=" | ">" | ">=" | "in" | "not_in" | "is" | "is_not",
                    [a, b],
                ) = (op, args)
                {
                    let t = self.test(op, a, b)?;
                    return Ok(self.bool(t));
                }
                let d = self.b.reg(Ty::Bool);
                let no = self.b.label();
                self.b.set(d, Src::K(0));
                self.cond(n, false, no)?;
                self.b.set(d, Src::K(1));
                self.b.mark(no);
                Ok(Value::new(T::Bool, &[Src::R(d)]))
            }
            ("choose", [test, a, b]) => {
                let c = self.cell_at(n, "");
                let (other, end) = (self.b.label(), self.b.label());
                let t = self.of(c);
                let out = self.fresh(t);
                self.cond(test, false, other)?;
                let before = self.known.clone();
                self.branch(c, &out, a)?;
                self.b.jump(end);
                self.b.mark(other);
                let after = std::mem::replace(&mut self.known, before);
                self.branch(c, &out, b)?;
                self.known = self.known.meet(&after);
                self.b.mark(end);
                let p = out.into_iter().map(Src::R).collect();
                Ok(Value { t, p })
            }
            ("walrus", [name, value]) => {
                let v = self.expr(value)?;
                let v = self.keep(&v);
                self.assign(name, &v)?;
                Ok(v)
            }
            ("neg" | "pos" | "~", [x]) => {
                let v = self.load_at(x)?;
                let want = if op == "~" {
                    mix::INT | mix::BOOL
                } else {
                    mix::NUMBER
                };
                let v = self.solo(&v, want, "R_TYPE", x.span);
                self.cases(&v, None, "R_TYPE", x.span, &mut |p, v| p.sign(op, v, x, n))
            }
            ("+" | "-" | "*" | "/" | "//" | "%" | "**" | "&" | "|" | "^" | "<<" | ">>", [a, b]) => {
                self.operation(op, a, b, n)
            }
            ("index", [c, i]) => self.index(c, i, n),
            ("slice", [c, from, to, step @ ..]) => {
                let c = self.load_at(c)?;
                self.slice(&c, from, to, step.first(), span)
            }
            ("call", [f, args @ ..]) => self.invoke(f, args, n),
            (".", [m, name]) => self.member(m, name.atom()?, n),
            ("lambda", _) => self.plain(
                n,
                "a lambda is only supported as key=, in map and in filter",
            ),
            ("*", _) => self.plain(n, "* is only supported in a list, print or a call of zip"),
            _ => self.plain(n, "this form is not supported"),
        }
    }
    /// A sign in front of a number.
    fn sign(&mut self, op: &str, v: &Value, x: &'a Node<'a>, n: &'a Node<'a>) -> Result<Value> {
        let span = n.span;
        match (op, v.t) {
            (_, T::Any) | ("pos", T::Int | T::Float | T::Nat | T::Wide) => Ok(v.clone()),
            ("neg", T::Float) => {
                let d = self.b.reg(F64);
                let a = v.p[0];
                let ty = F64;
                self.b.ops.push(Op::Un {
                    op: Un::Neg,
                    ty,
                    d,
                    a,
                });
                Ok(Value::new(T::Float, &[Src::R(d)]))
            }
            ("~", T::Wide) => {
                let p = [(U64, 0), (I64, 1)];
                let p = p.map(|(ty, i)| self.b.bin(Bin::Xor, ty, v.p[i], Src::K(u64::MAX)));
                Ok(Value::new(T::Wide, &p))
            }
            ("neg", T::Wide) => self.arith("-", &Self::int(0), v, span, n),
            ("~", _) => {
                let v = self.as_int(v, x.span)?;
                let r = self.b.bin(Bin::Xor, I64, v.p[0], Src::K(u64::MAX));
                Ok(Value::new(T::Int, &[r]))
            }
            ("neg", T::Nat) if self.wide => self.arith("-", &Self::int(0), v, span, n),
            _ => {
                let v = self.as_int(v, x.span)?;
                self.arith("-", &Self::int(0), &v, span, n)
            }
        }
    }
    fn branch(&mut self, c: Cell, out: &[Reg], n: &'a Node<'a>) -> Result<()> {
        let v = self.expr(n)?;
        self.merge(c, v.t, "the other branch", n.span)?;
        let v = self.coerce(&v, self.of(c), n.span);
        self.hold(out, &v);
        Ok(())
    }
    /// `and` and `or` yield one of their operands.
    fn either(&mut self, n: &'a Node<'a>, or: bool, items: &'a [Node<'a>]) -> Result<Value> {
        let c = self.cell_at(n, "");
        let t = self.of(c);
        let out = self.fresh(t);
        let end = self.b.label();
        for (i, x) in items.iter().enumerate() {
            self.branch(c, &out, x)?;
            if i + 1 < items.len() {
                let v = Value {
                    t,
                    p: out.iter().map(|r| Src::R(*r)).collect(),
                };
                let test = self.truth(&v);
                self.b.branch(test.0, test.1, test.2, test.3, or, end);
            }
        }
        self.b.mark(end);
        let p = out.into_iter().map(Src::R).collect();
        Ok(Value { t, p })
    }
    fn atom(&mut self, s: &'a str, span: Span) -> Result<Value> {
        match s {
            "True" | "False" => return Ok(Value::new(T::Bool, &[Src::K((s == "True").into())])),
            "None" => return Ok(Value::none()),
            "__name__" => return Ok(self.literal("__main__")),
            _ => {}
        }
        let c = s.as_bytes()[0];
        if c.is_ascii_digit() || c == b'.' {
            if let Some(v) = integer(s) {
                return self.number(v, span);
            }
            let text = s.replace('_', "");
            return match text.parse::<f64>() {
                Ok(v) if !text.starts_with("0x") => {
                    Ok(Value::new(T::Float, &[Src::K(v.to_bits())]))
                }
                _ => Err(span.err("E_NUMBER", format!("invalid number '{s}'"))),
            };
        }
        if let Some(v) = self.find(s) {
            return Ok(self.read_var(v, s, span));
        }
        let text = if self.callee(s).is_some() || self.builtin(s) {
            format!("'{s}' is a function, functions are not values here")
        } else {
            format!("unknown name '{s}'")
        };
        Err(span.err("E_NAME", text))
    }
    pub fn pack(&mut self, n: &Node<'a>, all: &[Value]) -> Value {
        let types: Vec<T> = all.iter().map(|v| v.t).collect();
        let t = self.tuple_at(n, &types);
        let to = self.elements(t);
        let mut p = Vec::new();
        for (v, t) in all.iter().zip(to) {
            p.extend(self.coerce(v, t, n.span).p);
        }
        Value { t, p }
    }

    // Truth and comparisons.
    pub fn truth(&mut self, v: &Value) -> Test {
        let zero = Src::K(0);
        match v.t {
            T::None | T::Any => (Bin::Ne, I64, zero, zero),
            T::Bool => (Bin::Ne, Ty::Bool, v.p[0], zero),
            T::Int | T::Nat => (Bin::Ne, I64, v.p[0], zero),
            T::Wide => {
                let any = self.b.bin(Bin::Or, U64, v.p[0], v.p[1]);
                (Bin::Ne, U64, any, zero)
            }
            T::Float => (Bin::Ne, F64, v.p[0], zero),
            T::Mix(_) => {
                let r = self.cases(v, Some(T::Bool), "", Span::default(), &mut |p, x| {
                    let t = p.truth(x);
                    Ok(p.bool(t))
                });
                (Bin::Ne, Ty::Bool, r.map_or(zero, |v| v.p[0]), zero)
            }
            T::Str | T::Bytes => (Bin::Ne, U64, v.p[1], zero),
            T::List(_) | T::Row(_) | T::Set(_) | T::Dict(..) => {
                (Bin::Ne, U64, self.length(v), zero)
            }
            T::Found(_) => (Bin::Eq, I64, zero, zero),
            T::Tuple(_) | T::Fixed(_) => {
                let n = self.elements(v.t).len() as u64;
                (Bin::Ne, I64, Src::K(n), zero)
            }
            T::Opt(_) => {
                let inner = self.inside(v);
                // Only look behind the tag when it is set.
                let d = self.b.reg(Ty::Bool);
                let end = self.b.label();
                self.b.set(d, v.p[0]);
                self.b.branch(Bin::Eq, Ty::Bool, v.p[0], zero, true, end);
                let t = self.truth(&inner);
                let r = self.bool(t).p[0];
                self.b.set(d, r);
                self.b.mark(end);
                (Bin::Ne, Ty::Bool, Src::R(d), zero)
            }
        }
    }
    /// Go to a label when the truth of an expression equals `when`.
    pub fn cond(&mut self, n: &'a Node<'a>, when: bool, to: u32) -> Result<()> {
        let test = match n.call() {
            Ok(("not", [x])) => return self.cond(x, !when, to),
            Ok((op @ ("and" | "or"), items)) => {
                let or = op == "or";
                let (last, first) = items.split_last().unwrap();
                let skip = self.b.label();
                for x in first {
                    // The first operand that decides ends the evaluation.
                    self.cond(x, or, if when == or { to } else { skip })?;
                }
                let before = self.known.clone();
                self.cond(last, when, to)?;
                self.known = before;
                self.b.mark(skip);
                return Ok(());
            }
            Ok(("compare", items)) => {
                let skip = self.b.label();
                let out = if when { skip } else { to };
                let first = self.expr(&items[0])?;
                let mut left = self.keep(&first);
                let n = items.len() / 2;
                if items.iter().step_by(2).any(|n| self.edge(n)) {
                    self.widen();
                }
                for i in 0..n {
                    let (op, right) = (items[2 * i + 1].atom()?, &items[2 * i + 2]);
                    let t = if matches!(op, "in" | "not_in" | "is" | "is_not") {
                        return self.plain(right, "split this chain of comparisons with and");
                    } else {
                        let v = self.expr(right)?;
                        let v = self.keep(&v);
                        let t = self.compare(op, &left, &v, right.span)?;
                        left = v;
                        t
                    };
                    if i + 1 == n {
                        self.b.branch(t.0, t.1, t.2, t.3, when, to);
                    } else {
                        self.b.branch(t.0, t.1, t.2, t.3, false, out);
                    }
                }
                self.b.mark(skip);
                return Ok(());
            }
            Ok((op, [a, b]))
                if matches!(
                    op,
                    "==" | "!=" | "<" | "<=" | ">" | ">=" | "in" | "not_in" | "is" | "is_not"
                ) =>
            {
                self.test(op, a, b)?
            }
            _ => {
                let v = self.expr(n)?;
                self.truth(&v)
            }
        };
        self.b.branch(test.0, test.1, test.2, test.3, when, to);
        Ok(())
    }
    fn opposite(&mut self, t: Test) -> Test {
        let (op, ty, a, b) = t;
        match (op, ty) {
            (Bin::Ne, _) => (Bin::Eq, ty, a, b),
            (Bin::Eq, _) => (Bin::Ne, ty, a, b),
            _ => {
                let v = self.bool(t).p[0];
                (Bin::Eq, Ty::Bool, v, Src::K(0))
            }
        }
    }
    fn test(&mut self, op: &str, a: &'a Node<'a>, b: &'a Node<'a>) -> Result<Test> {
        let order = matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=");
        if order && (self.edge(a) || self.edge(b)) {
            self.widen();
        }
        if let Ok(("call", [f, x])) = a.call()
            && f.is("type")
            && self.callee("type").is_none()
        {
            let v = self.expr(x)?;
            let kinds = match b.call() {
                Ok(("tuple" | "list" | "set", all)) => all,
                _ => std::slice::from_ref(b),
            };
            let r = self.is_type(&v, kinds, true);
            let same = matches!(op, "==" | "is" | "in");
            return Ok((if same { Bin::Ne } else { Bin::Eq }, Ty::Bool, r, Src::K(0)));
        }
        match op {
            "in" | "not_in" => {
                let v = self.expr(a)?;
                let v = self.keep(&v);
                let t = self.contains(&v, b)?;
                Ok(if op == "in" { t } else { self.opposite(t) })
            }
            "is" | "is_not" => {
                let t = if b.is("None") {
                    let v = self.expr(a)?;
                    self.is_none(&v)
                } else {
                    let (x, y) = (self.expr(a)?, self.expr(b)?);
                    match (x.t, y.t) {
                        (T::Bool, T::Bool) => (Bin::Eq, Ty::Bool, x.p[0], y.p[0]),
                        (
                            T::List(_) | T::Dict(..) | T::Set(_),
                            T::List(_) | T::Dict(..) | T::Set(_),
                        ) => (Bin::Eq, U64, x.p[0], y.p[0]),
                        (T::Any, _) | (_, T::Any) => (Bin::Ne, I64, Src::K(0), Src::K(0)),
                        _ => return self.plain(b, "use == to compare values, is works with None"),
                    }
                };
                Ok(if op == "is" { t } else { self.opposite(t) })
            }
            _ => {
                let x = if self.calm(b) {
                    self.glance(a)?
                } else {
                    self.expr(a)?
                };
                let x = self.keep_over(&x, b);
                let y = self.glance(b)?;
                self.compare(op, &x, &y, b.span)
            }
        }
    }
    /// A limit that 64 bits cannot pass, so what it is compared with needs more.
    fn edge(&self, n: &Node) -> bool {
        self.constant(n)
            .is_some_and(|v| v >= i64::MAX.into() || v <= i64::MIN.into())
    }
    fn is_none(&mut self, v: &Value) -> Test {
        match v.t {
            T::None => (Bin::Eq, I64, Src::K(0), Src::K(0)),
            T::Opt(_) => (Bin::Eq, Ty::Bool, v.p[0], Src::K(0)),
            _ => (Bin::Ne, I64, Src::K(0), Src::K(0)),
        }
    }
    /// A copy of a value, if evaluating another operand can change it.
    pub fn keep_over(&mut self, v: &Value, later: &Node) -> Value {
        fn writes(n: &Node) -> bool {
            n.list()
                .is_ok_and(|v| v.iter().any(|n| n.is("walrus") || writes(n)))
        }
        if writes(later) {
            self.keep(v)
        } else {
            v.clone()
        }
    }
    fn never() -> Test {
        (Bin::Ne, I64, Src::K(0), Src::K(0))
    }
    pub fn compare(&mut self, op: &str, a: &Value, b: &Value, at: Span) -> Result<Test> {
        let name = op;
        let op = Bin::parse(op).unwrap();
        if matches!(op, Bin::Eq | Bin::Ne) {
            let t = self.equal(a, b, at)?;
            return Ok(if op == Bin::Eq { t } else { self.opposite(t) });
        }
        let (a, b) = (self.unwrap(a, at), self.unwrap(b, at));
        let zero = Src::K(0);
        Ok(match (a.t, b.t) {
            (T::Any, _) | (_, T::Any) => Self::never(),
            (T::Mix(_), _) | (_, T::Mix(_)) => {
                let r = self.mixed_compare(name, &a, &b, at)?;
                (Bin::Ne, Ty::Bool, r.p[0], zero)
            }
            (T::Wide, T::Int | T::Nat | T::Bool | T::Wide)
            | (T::Int | T::Nat | T::Bool, T::Wide) => {
                let ([al, ah], [bl, bh]) = (self.broad(&a), self.broad(&b));
                let strict = match op {
                    Bin::Le => Bin::Lt,
                    Bin::Ge => Bin::Gt,
                    _ => op,
                };
                let high = self.b.bin(strict, I64, ah, bh);
                let same = self.b.bin(Bin::Eq, I64, ah, bh);
                let low = self.b.bin(op, U64, al, bl);
                let low = self.b.bin(Bin::And, Ty::Bool, same, low);
                let r = self.b.bin(Bin::Or, Ty::Bool, high, low);
                (Bin::Ne, Ty::Bool, r, zero)
            }
            (T::Int | T::Bool, T::Int | T::Bool) => (op, I64, a.p[0], b.p[0]),
            (T::Nat, T::Nat) => (op, U64, a.p[0], b.p[0]),
            (T::Int | T::Nat | T::Wide | T::Bool | T::Float, T::Float)
            | (T::Float, T::Int | T::Nat | T::Wide | T::Bool) => self.against(op, &a, &b, at)?,
            (T::Int, T::Nat) | (T::Nat, T::Int) => {
                // A negative number is below every unsigned one.
                let signed = if a.t == T::Int { a.p[0] } else { b.p[0] };
                let d = self.b.reg(Ty::Bool);
                let end = self.b.label();
                let small = (a.t == T::Int) == matches!(op, Bin::Lt | Bin::Le);
                self.b.set(d, Src::K(small.into()));
                self.b.branch(Bin::Lt, I64, signed, zero, true, end);
                let r = self.b.bin(op, U64, a.p[0], b.p[0]);
                self.b.set(d, r);
                self.b.mark(end);
                (Bin::Ne, Ty::Bool, Src::R(d), zero)
            }
            (T::Set(_), T::Set(_)) => {
                let (small, large) = match op {
                    Bin::Lt | Bin::Le => (&a, &b),
                    _ => (&b, &a),
                };
                let args = [small.clone(), large.clone()];
                let r = self.lib("_within", &args, at)?.p[0];
                if matches!(op, Bin::Le | Bin::Ge) {
                    return Ok((Bin::Ne, Ty::Bool, r, zero));
                }
                let (n, m) = (self.length(&a), self.length(&b));
                let more = self.b.bin(Bin::Ne, U64, n, m);
                let both = self.b.bin(Bin::And, U64, r, more);
                (Bin::Ne, U64, both, zero)
            }
            _ => {
                let r = self.order(&a, &b, at)?;
                (op, I64, r, zero)
            }
        })
    }
    /// Compare numbers of which at least one is a float. A large integer is
    /// rounded first, so it is looked at again if the rounded one is equal.
    fn against(&mut self, op: Bin, a: &Value, b: &Value, at: Span) -> Result<Test> {
        let (x, y) = (self.coerce(a, T::Float, at), self.coerce(b, T::Float, at));
        let t = (op, F64, x.p[0], y.p[0]);
        let exact = |v: &Value| match (v.t, v.p[0]) {
            (T::Bool, _) => true,
            (T::Float, Src::K(k)) => f64::from_bits(k).abs() < (1u64 << 53) as f64,
            (T::Int, Src::K(k)) => (k as i64).unsigned_abs() <= 1 << 53,
            _ => false,
        };
        if (a.t, b.t) == (T::Float, T::Float) || exact(a) || exact(b) {
            return Ok(t);
        }
        let d = self.b.bin(op, F64, t.2, t.3);
        let (r, end) = (self.b.reg(Ty::Bool), self.b.label());
        self.b.set(r, d);
        self.b.branch(Bin::Ne, F64, t.2, t.3, true, end);
        let first = a.t != T::Float;
        let (whole, other) = if first { (a, b) } else { (b, a) };
        let mut args = self.halves(whole);
        args.push(other.clone());
        let side = self.lib("_beside", &args, at)?.p[0];
        let zero = Src::K(0);
        let (x, y) = if first { (side, zero) } else { (zero, side) };
        let d = self.b.bin(op, I64, x, y);
        self.b.set(r, d);
        self.b.mark(end);
        Ok((Bin::Ne, Ty::Bool, Src::R(r), zero))
    }
    /// -1, 0 or 1 for values of a type that has an order.
    pub fn order(&mut self, a: &Value, b: &Value, at: Span) -> Result<Src> {
        let (a, b) = (self.unwrap(a, at), self.unwrap(b, at));
        if let Some([a, b]) = self.both_bytes(&a, &b, at)? {
            return self.order(&a, &b, at);
        }
        Ok(match (a.t, b.t) {
            (T::Any, _) | (_, T::Any) => Src::K(0),
            (T::Mix(_), _) | (_, T::Mix(_)) => {
                let want = Some(T::Int);
                let r = self.pairs(&a, &b, want, at, &mut |p, x, y| {
                    p.ordered(x, y, want, at, &mut |p, x, y| {
                        Ok(Value::new(T::Int, &[p.order(x, y, at)?]))
                    })
                })?;
                r.p[0]
            }
            (T::Str, T::Str) | (T::Bytes, T::Bytes) => self.lib("_compare", &[a, b], at)?.p[0],
            (T::List(_), T::List(_)) => self.lib("_compare_lists", &[a, b], at)?.p[0],
            (T::Row(_), T::Row(_) | T::Tuple(_)) | (T::Tuple(_), T::Row(_)) => {
                let (x, y) = (self.list_of(&a, at)?, self.list_of(&b, at)?);
                self.order(&x, &y, at)?
            }
            (T::Fixed(_), T::Fixed(_)) => {
                let (a, b) = (self.peek(&a), self.peek(&b));
                self.order(&a, &b, at)?
            }
            (T::Tuple(_), T::Tuple(_)) => {
                let (ta, tb) = (self.elements(a.t), self.elements(b.t));
                let d = self.b.reg(I64);
                let end = self.b.label();
                let (mut i, mut j) = (0, 0);
                for (x, y) in ta.iter().zip(&tb) {
                    let (n, m) = (self.parts(*x).len(), self.parts(*y).len());
                    let x = Value::new(*x, &cut(&a, i, n));
                    let y = Value::new(*y, &cut(&b, j, m));
                    (i, j) = (i + n, j + m);
                    let r = self.order(&x, &y, at)?;
                    self.b.set(d, r);
                    self.b.branch(Bin::Ne, I64, r, Src::K(0), true, end);
                }
                let rest = (ta.len() as i64 - tb.len() as i64).signum();
                self.b.set(d, Src::K(rest as u64));
                self.b.mark(end);
                Src::R(d)
            }
            (
                T::Int | T::Nat | T::Wide | T::Bool | T::Float,
                T::Int | T::Nat | T::Wide | T::Bool | T::Float,
            ) => {
                let less = self.compare("<", &a, &b, at)?;
                let less = self.bool(less).p[0];
                let more = self.compare(">", &a, &b, at)?;
                let more = self.bool(more).p[0];
                self.b.bin(Bin::Sub, I64, more, less)
            }
            _ => {
                return self.no_order(&a, &b, at);
            }
        })
    }
    pub fn no_order<X>(&self, a: &Value, b: &Value, at: Span) -> Result<X> {
        let text = format!("{} and {} have no order", self.show(a.t), self.show(b.t));
        Err(at.err("E_TYPE", text))
    }
    pub fn equal(&mut self, a: &Value, b: &Value, at: Span) -> Result<Test> {
        use T::*;
        if let Some([a, b]) = self.both_bytes(a, b, at)? {
            return self.equal(&a, &b, at);
        }
        let zero = Src::K(0);
        Ok(match (a.t, b.t) {
            (Any, _) | (_, Any) => Self::never(),
            (None, _) => self.is_none(b),
            (_, None) => self.is_none(a),
            (Opt(_), _) | (_, Opt(_)) => {
                let (tag, x) = self.opened(a);
                let (other, y) = self.opened(b);
                let d = self.b.reg(Ty::Bool);
                let end = self.b.label();
                let same = self.b.bin(Bin::Eq, Ty::Bool, tag, other);
                self.b.set(d, same);
                let both = self.b.bin(Bin::And, Ty::Bool, tag, other);
                self.b.branch(Bin::Eq, Ty::Bool, both, zero, true, end);
                let t = self.equal(&x, &y, at)?;
                let r = self.bool(t).p[0];
                self.b.set(d, r);
                self.b.mark(end);
                (Bin::Ne, Ty::Bool, Src::R(d), zero)
            }
            (Mix(_), t) | (t, Mix(_)) if self.mask(t) != 0 => {
                (Bin::Ne, Ty::Bool, self.mixed_equal(a, b, at)?, zero)
            }
            (Wide, Int | Nat | Bool | Wide) | (Int | Nat | Bool, Wide) => {
                let ([al, ah], [bl, bh]) = (self.broad(a), self.broad(b));
                let low = self.b.bin(Bin::Xor, U64, al, bl);
                let high = self.b.bin(Bin::Xor, U64, ah, bh);
                let any = self.b.bin(Bin::Or, U64, low, high);
                (Bin::Eq, U64, any, zero)
            }
            (Int | Bool, Int | Bool) | (Nat, Nat) => (Bin::Eq, I64, a.p[0], b.p[0]),
            (Int, Nat) | (Nat, Int) => {
                let signed = if a.t == Int { a.p[0] } else { b.p[0] };
                let fits = self.b.bin(Bin::Ge, I64, signed, zero);
                let same = self.b.bin(Bin::Eq, I64, a.p[0], b.p[0]);
                let both = self.b.bin(Bin::And, Ty::Bool, fits, same);
                (Bin::Ne, Ty::Bool, both, zero)
            }
            (Float, Int | Nat | Wide | Bool | Float) | (Int | Nat | Wide | Bool, Float) => {
                self.against(Bin::Eq, a, b, at)?
            }
            (Str, Str) | (Bytes, Bytes) => self.same_text(a, b),
            (List(_), List(_)) => {
                let r = self.lib("_equal_lists", &[a.clone(), b.clone()], at)?;
                (Bin::Ne, Ty::Bool, r.p[0], zero)
            }
            (Row(_), Row(_) | Tuple(_)) | (Tuple(_), Row(_)) => {
                let (x, y) = (self.list_of(a, at)?, self.list_of(b, at)?);
                self.equal(&x, &y, at)?
            }
            (Dict(..), Dict(..)) => {
                let r = self.lib("_equal_dicts", &[a.clone(), b.clone()], at)?;
                (Bin::Ne, Ty::Bool, r.p[0], zero)
            }
            (Set(_), Set(_)) => {
                let r = self.lib("_within", &[a.clone(), b.clone()], at)?.p[0];
                let (n, m) = (self.length(a), self.length(b));
                let same = self.b.bin(Bin::Eq, U64, n, m);
                let both = self.b.bin(Bin::And, Ty::Bool, r, same);
                (Bin::Ne, Ty::Bool, both, zero)
            }
            (Fixed(_), Fixed(_)) => {
                let (a, b) = (self.peek(a), self.peek(b));
                self.equal(&a, &b, at)?
            }
            (Tuple(_), Tuple(_)) => {
                if self.elements(a.t).len() != self.elements(b.t).len() {
                    return Ok(Self::never());
                }
                let (ta, tb) = (self.elements(a.t), self.elements(b.t));
                let d = self.b.reg(Ty::Bool);
                let end = self.b.label();
                self.b.set(d, zero);
                let (mut i, mut j) = (0, 0);
                for (x, y) in ta.into_iter().zip(tb) {
                    let (n, m) = (self.parts(x).len(), self.parts(y).len());
                    let x = Value::new(x, &cut(a, i, n));
                    let y = Value::new(y, &cut(b, j, m));
                    (i, j) = (i + n, j + m);
                    let t = self.equal(&x, &y, at)?;
                    self.b.branch(t.0, t.1, t.2, t.3, false, end);
                }
                self.b.set(d, Src::K(1));
                self.b.mark(end);
                (Bin::Ne, Ty::Bool, Src::R(d), zero)
            }
            // Values of different kinds are never equal.
            _ => Self::never(),
        })
    }
    /// The tag and the inside of a value that may be None.
    pub fn opened(&mut self, v: &Value) -> (Src, Value) {
        match v.t {
            T::Opt(_) => (v.p[0], self.inside(v)),
            _ => (Src::K(1), v.clone()),
        }
    }
    fn same_text(&mut self, a: &Value, b: &Value) -> Test {
        let single = |v: &Value, all: &HashMap<Reg, u8>| match v.p[0] {
            Src::R(r) => all.get(&r).copied(),
            Src::K(_) => None,
        };
        let (one, other) = match (single(a, &self.singles), single(b, &self.singles)) {
            (_, Some(c)) => (c, a),
            (Some(c), _) => (c, b),
            _ => {
                let [r] = self
                    .b
                    .host(Host::Equal, &[a.p[0], a.p[1], b.p[0], b.p[1]], [Ty::Bool]);
                return (Bin::Ne, Ty::Bool, r, Src::K(0));
            }
        };
        let c = Src::K(one.into());
        if other.p[1] == Src::K(1) {
            let v = self.b.load(BYTE, other.p[0], Src::K(0));
            return (Bin::Eq, BYTE, v, c);
        }
        let d = self.b.reg(Ty::Bool);
        let end = self.b.label();
        self.b.set(d, Src::K(0));
        self.b
            .branch(Bin::Ne, U64, other.p[1], Src::K(1), true, end);
        let v = self.b.load(BYTE, other.p[0], Src::K(0));
        let r = self.b.bin(Bin::Eq, BYTE, v, c);
        self.b.set(d, r);
        self.b.mark(end);
        (Bin::Ne, Ty::Bool, Src::R(d), Src::K(0))
    }
    /// A key as the type of the container, and whether it kept its value. A key
    /// of an unrelated type has no such form.
    pub fn fit(&mut self, v: &Value, to: T, at: Span) -> Option<(Value, Src)> {
        use T::*;
        let yes = Src::K(1);
        let and = |p: &mut Self, a: Src, b: Src| match (a, b) {
            (Src::K(1), x) | (x, Src::K(1)) => x,
            _ => p.b.bin(Bin::And, Ty::Bool, a, b),
        };
        Some(match (v.t, to) {
            (a, b) if a == b => (v.clone(), yes),
            // Nothing ever has this type.
            (Any, _) | (_, Any) => (self.zero(to), Src::K(0)),
            (None, Opt(_)) | (Bool, Int | Nat | Float) | (Int | Nat | Wide, Float) => {
                (self.coerce(v, to, at), yes)
            }
            (Int | Nat | Bool, Wide) => (self.coerce(v, to, at), yes),
            (Wide, Int) => {
                let sign = self.b.bin(Bin::Shr, I64, v.p[0], Src::K(63));
                let ok = self.b.bin(Bin::Eq, I64, v.p[1], sign);
                (Value::new(Int, &v.p[..1]), ok)
            }
            (Wide, Nat | Bool) => {
                let (v, ok) = self.fit(v, Int, at)?;
                let (v, good) = self.fit(&v, to, at)?;
                (v, and(self, ok, good))
            }
            (Int, Nat) | (Nat, Int) => {
                let ok = self.b.bin(Bin::Ge, I64, v.p[0], Src::K(0));
                (Value::new(to, &v.p), ok)
            }
            (Int | Nat, Bool) => {
                let ok = self.b.bin(Bin::Le, U64, v.p[0], Src::K(1));
                let bit = self.b.bin(Bin::And, U64, v.p[0], Src::K(1));
                (Value::new(Bool, &[bit]), ok)
            }
            (Float, Int | Bool | Nat | Wide) => {
                let (d, ok) = (self.b.reg(I64), self.b.reg(Ty::Bool));
                let end = self.b.label();
                let edge = |x: f64| Src::K(x.to_bits());
                self.b.set(d, Src::K(0));
                self.b.set(ok, Src::K(0));
                let (low, high) = (edge(-(2f64.powi(63))), edge(2f64.powi(63)));
                self.b.branch(Bin::Ge, F64, v.p[0], low, false, end);
                self.b.branch(Bin::Lt, F64, v.p[0], high, false, end);
                let whole = self.b.convert(F64, I64, v.p[0]);
                self.b.set(d, whole);
                let back = self.b.convert(I64, F64, whole);
                let same = self.b.bin(Bin::Eq, F64, back, v.p[0]);
                self.b.set(ok, same);
                self.b.mark(end);
                let (v, exact) = self.fit(&Value::new(Int, &[Src::R(d)]), to, at)?;
                (v, and(self, Src::R(ok), exact))
            }
            (Opt(_), Opt(b)) => {
                let inner = self.inside(v);
                let (x, ok) = self.fit(&inner, self.of(b), at)?;
                let absent = self.b.bin(Bin::Eq, Ty::Bool, v.p[0], Src::K(0));
                let mut p = vec![v.p[0]];
                p.extend(x.p);
                (
                    Value { t: to, p },
                    self.b.bin(Bin::Or, Ty::Bool, absent, ok),
                )
            }
            (_, Opt(b)) => {
                let (x, ok) = self.fit(v, self.of(b), at)?;
                let mut p = vec![yes];
                p.extend(x.p);
                (Value { t: to, p }, ok)
            }
            (Opt(_), _) => {
                let inner = self.inside(v);
                let (x, ok) = self.fit(&inner, to, at)?;
                (x, and(self, v.p[0], ok))
            }
            (Mix(m), Mix(n)) if m & n & !mix::WIDE == m & !mix::WIDE => (self.mixed(v, n, at), yes),
            (Mix(_), _) => self.plain_key(v, to, at)?,
            (t, Mix(n)) if self.mask(t) != 0 => self.mixed_key(v, n, at),
            (Tuple(_), Tuple(_)) => {
                let (from, types) = (self.elements(v.t), self.elements(to));
                if from.len() != types.len() {
                    return Option::None;
                }
                let (mut p, mut all, mut i) = (Vec::new(), yes, 0);
                for (t, to) in from.into_iter().zip(types) {
                    let n = self.parts(t).len();
                    let (x, ok) = self.fit(&Value::new(t, &cut(v, i, n)), to, at)?;
                    i += n;
                    p.extend(x.p);
                    all = and(self, all, ok);
                }
                (Value { t: to, p }, all)
            }
            (Tuple(_), Row(c)) => {
                let t = self.of(c);
                let same = self.elements(v.t).iter().all(|x| *x == t);
                same.then(|| (self.as_row(v, c, at), yes))?
            }
            _ => return Option::None,
        })
    }
    /// The entry of a key in a dict or a set, or minus one.
    pub fn seek(&mut self, c: &Value, v: &Value, at: Span) -> Result<Src> {
        let (T::Set(k) | T::Dict(k, ..)) = c.t else {
            return Ok(Src::K(u64::MAX));
        };
        let k = self.of(k);
        self.hashable(v.t, at)?;
        if v.t == T::Any || k == T::Any {
            return Ok(Src::K(u64::MAX));
        }
        let Some((key, exact)) = self.fit(v, k, at) else {
            if !self.kin(v.t, k) {
                return Ok(Src::K(u64::MAX));
            }
            return self.wrong(at, &format!("a key of type {}", self.show(k)), v.t);
        };
        let d = self.b.reg(I64);
        let end = self.b.label();
        self.b.set(d, Src::K(u64::MAX));
        if exact != Src::K(1) {
            self.b
                .branch(Bin::Ne, Ty::Bool, exact, Src::K(0), false, end);
        }
        let e = self.lib("_find_key", &[c.clone(), key], at)?;
        self.b.set(d, e.p[0]);
        self.b.mark(end);
        Ok(Src::R(d))
    }
    /// Only what cannot change is a key.
    fn hashable(&self, t: T, at: Span) -> Result<()> {
        match t {
            T::List(_) | T::Set(_) | T::Dict(..) | T::Fixed(_) => {
                self.wrong(at, "a key that cannot change, use tuple(...)", t)
            }
            T::Row(c) | T::Opt(c) => self.hashable(self.of(c), at),
            T::Tuple(_) => self
                .elements(t)
                .into_iter()
                .try_for_each(|t| self.hashable(t, at)),
            _ => Ok(()),
        }
    }
    /// Whether a value can be in a container of `t`.
    pub fn kin(&self, a: T, b: T) -> bool {
        use T::*;
        let group = |t| match self.mask(t) {
            m if m & mix::NUMBER != 0 => m | mix::NUMBER,
            m => m,
        };
        match (a, b) {
            (Any, _) | (_, Any) => true,
            (None, Opt(_)) => true,
            (Opt(a), b) => self.kin(self.of(a), b),
            (a, Opt(b)) => self.kin(a, self.of(b)),
            (Tuple(x), Tuple(y)) => self.tuples[x as usize].len() == self.tuples[y as usize].len(),
            (Tuple(_), Row(_)) | (Row(_), Tuple(_)) => true,
            _ => {
                group(a) & group(b) != 0 || std::mem::discriminant(&a) == std::mem::discriminant(&b)
            }
        }
    }
    fn contains(&mut self, v: &Value, n: &'a Node<'a>) -> Result<Test> {
        let at = n.span;
        if let Ok(("tuple" | "list" | "set", items)) = n.call()
            && !items.iter().any(|n| matches!(n.call(), Ok(("*", [_]))))
        {
            if n.call()?.0 == "set" {
                self.hashable(v.t, at)?;
            }
            // All items come first, as one of them can fail.
            let mut all = Vec::new();
            for (i, x) in items.iter().enumerate() {
                let x = self.expr(x)?;
                let later = items[i + 1..].iter();
                all.push(later.fold(x, |x, n| self.keep_over(&x, n)));
            }
            let d = self.b.reg(Ty::Bool);
            let end = self.b.label();
            self.b.set(d, Src::K(1));
            for x in all {
                let t = self.equal(v, &x, at)?;
                self.b.branch(t.0, t.1, t.2, t.3, true, end);
            }
            self.b.set(d, Src::K(0));
            self.b.mark(end);
            return Ok((Bin::Ne, Ty::Bool, Src::R(d), Src::K(0)));
        }
        if let Ok(("call", [f, args @ ..])) = n.call() {
            if f.is("range") && self.builtin("range") && args.len() < 3 {
                if args.iter().any(|n| self.edge(n)) {
                    self.widen();
                }
                let first = self.load_at(&args[0])?;
                let (lo, hi) = match args {
                    [_, hi] => (first, self.load_at(hi)?),
                    _ => (Self::int(0), first),
                };
                let a = self.compare(">=", v, &lo, at)?;
                let b = self.compare("<", v, &hi, at)?;
                let (a, b) = (self.bool(a).p[0], self.bool(b).p[0]);
                let both = self.b.bin(Bin::And, Ty::Bool, a, b);
                return Ok((Bin::Ne, Ty::Bool, both, Src::K(0)));
            }
            if let (Ok((".", [d, name])), []) = (f.call(), args)
                && name.is("keys")
            {
                return self.contains(v, d);
            }
        }
        let c = self.load_at(n)?;
        let c = self.solo(&c, mix::STR | mix::BYTES, "R_TYPE", at);
        let c = if self.is_array(&c) && v.t == T::Bytes {
            self.view(&c, at)?
        } else {
            c
        };
        let (T::List(k) | T::Set(k) | T::Dict(k, ..)) = c.t else {
            if let (T::Str, T::Str) | (T::Bytes, T::Bytes) = (v.t, c.t) {
                let end = Value::new(T::Int, &[c.p[1]]);
                let r = self.lib("_find", &[c, v.clone(), Self::int(0), end], at)?;
                return Ok((Bin::Ge, I64, r.p[0], Src::K(0)));
            }
            if let (T::Int, T::Bytes) = (v.t, c.t) {
                let list = self.list_of(&c, at)?;
                let r = self.lib("_index_of", &[list, v.clone(), Self::int(0)], at)?;
                return Ok((Bin::Ge, I64, r.p[0], Src::K(0)));
            }
            if let T::Tuple(_) | T::Row(_) = c.t {
                let list = self.list_of(&c, at)?;
                let r = self.lib("_index_of", &[list, v.clone(), Self::int(0)], at)?;
                return Ok((Bin::Ge, I64, r.p[0], Src::K(0)));
            }
            if c.t == T::Any || v.t == T::Any {
                return Ok(Self::never());
            }
            return self.wrong(at, "something that contains values", c.t);
        };
        let k = self.of(k);
        if !matches!(c.t, T::List(_)) {
            self.hashable(v.t, at)?;
        }
        if !self.kin(v.t, k) {
            return Ok(Self::never());
        }
        let e = match c.t {
            T::List(_) => self.lib("_index_of", &[c, v.clone(), Self::int(0)], at)?.p[0],
            _ => self.seek(&c, v, at)?,
        };
        Ok((Bin::Ge, I64, e, Src::K(0)))
    }

    // Arithmetic.
    fn operation(
        &mut self,
        op: &str,
        a: &'a Node<'a>,
        b: &'a Node<'a>,
        n: &'a Node<'a>,
    ) -> Result<Value> {
        if op == "%" {
            if let Form::Text(s) = &a.form {
                return self.percent(s, false, b, n);
            }
            if let Ok(("bytes", [text])) = a.call()
                && let Form::Text(s) = &text.form
                && s.is_ascii()
            {
                let v = self.percent(s, true, b, n)?;
                return Ok(Value::new(T::Bytes, &v.p));
            }
            if self.constant(b) == Some(1 << 64) {
                let v = self.wrapped(a)?;
                return Ok(Value::new(T::Nat, &[v]));
            }
        }
        if op == "&" && !self.library_code() {
            for (mask, x) in [(b, a), (a, b)] {
                // Only low bits count, so nothing below can overflow.
                if let Some(m) = self.constant(mask).filter(|m| *m >= 0) {
                    let Ok(m) = u64::try_from(m) else { continue };
                    let v = self.wrapped(x)?;
                    let r = self.b.bin(Bin::And, U64, v, Src::K(m));
                    let t = if i64::try_from(m).is_ok() {
                        T::Int
                    } else {
                        T::Nat
                    };
                    return Ok(Value::new(t, &[r]));
                }
            }
            // A name has no effects, so it can come first.
            if let (Form::Atom(_), Form::List(_)) = (&b.form, &a.form) {
                let mask = self.expr(b)?;
                if mask.t == T::Nat {
                    let v = self.wrapped(a)?;
                    let r = self.b.bin(Bin::And, U64, v, mask.p[0]);
                    return Ok(Value::new(T::Nat, &[r]));
                }
            }
        }
        if op != "+" {
            let x = self.load_at(a)?;
            let x = self.keep_over(&x, b);
            let y = self.load_at(b)?;
            return self.arith(op, &x, &y, b.span, n);
        }
        let x = if self.calm(b) {
            self.glance(a)?
        } else {
            self.expr(a)?
        };
        let x = self.unwrap(&x, a.span);
        let x = self.keep_over(&x, b);
        let y = self.glance(b)?;
        let y = self.unwrap(&y, b.span);
        // Nothing else knows a list that was made for this sum.
        let made = matches!(a.call(), Ok(("+" | "list" | "listcomp", _)));
        if made && matches!((x.t, y.t), (T::List(_), T::List(_))) && !self.bytes_pair(&x, &y) {
            self.extend(&x, &y, b.span)?;
            return Ok(x);
        }
        self.arith(op, &x, &y, b.span, n)
    }
    /// Whether evaluating this cannot change a list.
    pub fn calm(&self, n: &'a Node<'a>) -> bool {
        match n.call() {
            Ok(("call", [f, args @ ..])) => {
                let plain = ["len", "min", "max", "abs", "ord", "chr", "str", "int"];
                self.path(f).is_some_and(|s| plain.contains(&s.as_str()))
                    && args.iter().all(|n| self.calm(n))
            }
            Ok(("lambda" | "walrus" | "gen" | "listcomp" | "setcomp" | "dictcomp", _)) => false,
            Ok((_, all)) => all.iter().all(|n| self.calm(n)),
            Err(_) => n.list().is_err(),
        }
    }
    /// A value for an operation that only reads it and keeps nothing. A slice
    /// of a list then needs no copy.
    pub fn glance(&mut self, n: &'a Node<'a>) -> Result<Value> {
        let Ok(("slice", [c, from, to])) = n.call() else {
            return self.expr(n);
        };
        let c = self.load_at(c)?;
        let T::List(k) = c.t else {
            return self.slice(&c, from, to, None, n.span);
        };
        let len = self.length(&c);
        let (lo, hi) = self.range(len, from, to)?;
        let data = self.load_word(U64, c.p[0], Src::K(0));
        let skip = self.b.bin(Bin::Mul, U64, lo, Src::K(self.stride(k)));
        let data = self.b.bin(Bin::Add, U64, data, skip);
        let len = self.b.bin(Bin::Sub, U64, hi, lo);
        let head = self.alloc(Src::K(32));
        for (i, v) in [data, len, Src::K(0), Src::K(0)].into_iter().enumerate() {
            self.store_word(head, i as u64, v);
        }
        Ok(Value::new(c.t, &[head]))
    }
    /// The low 64 bits of an integer expression.
    fn wrapped(&mut self, n: &'a Node<'a>) -> Result<Src> {
        if let Some(v) = self.constant(n) {
            return Ok(Src::K(v as u64));
        }
        if let Ok((op @ ("+" | "-" | "*" | "^" | "|" | "&"), [a, b])) = n.call() {
            let x = self.wrapped(a)?;
            let y = self.wrapped(b)?;
            return Ok(self.b.bin(Bin::parse(op).unwrap(), U64, x, y));
        }
        if let Ok(("<<", [a, b])) = n.call()
            && let Some(k) = self.constant(b).filter(|k| (0..64).contains(k))
        {
            let x = self.wrapped(a)?;
            return Ok(self.b.bin(Bin::Shl, U64, x, Src::K(k as u64)));
        }
        let v = self.load_at(n)?;
        match v.t {
            T::Int | T::Nat | T::Wide | T::Bool | T::Any => Ok(v.p[0]),
            t => self.wrong(n.span, "int", t),
        }
    }
    pub fn arith(
        &mut self,
        op: &str,
        a: &Value,
        b: &Value,
        at: Span,
        n: &Node<'a>,
    ) -> Result<Value> {
        use T::*;
        let number = |t| matches!(t, Int | Nat | Wide | Bool | Float);
        let whole = |t| matches!(t, Int | Nat | Wide | Bool);
        match (op, a.t, b.t) {
            (_, Any, _) | (_, _, Any) => {
                // A known text or list settles the type already.
                let t = if matches!(op, "+" | "*") && !number(a.t) {
                    a.t
                } else {
                    Any
                };
                let t = if op == "/" { Float } else { t };
                return Ok(if t == Any { self.any() } else { self.zero(t) });
            }
            ("+", List(_), _) | ("+", _, List(_)) if self.bytes_pair(a, b) => {
                if a.t == Bytes {
                    let v = self.frozen(b, at)?;
                    return self.lib("_concat", &[a.clone(), v], at);
                }
                let v = self.view(b, at)?;
                let r = self.new_array(n, "sum");
                self.extend(&r, a, at)?;
                self.extend(&r, &v, at)?;
                return Ok(r);
            }
            ("+", Str, Str) | ("+", Bytes, Bytes) => {
                return self.lib("_concat", &[a.clone(), b.clone()], at);
            }
            ("+", List(x), List(y)) => {
                let c = self.cell_at(n, "sum");
                self.pour(c, x, at)?;
                self.pour(c, y, at)?;
                let r = self.empty(List(c), 0);
                let (x, y) = (self.length(a), self.length(b));
                let room = self.b.bin(Bin::Add, U64, x, y);
                self.reserve(&r, room)?;
                self.lib("_extend", &[r.clone(), a.clone()], at)?;
                self.lib("_extend", &[r.clone(), b.clone()], at)?;
                return Ok(r);
            }
            ("+", Row(c), Row(_) | Tuple(_)) | ("+", Tuple(_), Row(c)) => {
                let (x, y) = (self.list_of(a, at)?, self.list_of(b, at)?);
                let r = self.empty(List(c), 0);
                self.extend(&r, &x, at)?;
                self.extend(&r, &y, at)?;
                return Ok(Value { t: Row(c), p: r.p });
            }
            ("*", Row(c), t) if whole(t) => {
                let k = self.as_int(b, at)?;
                let list = self.list_of(a, at)?;
                let r = self.lib("_repeat_list", &[list, k], at)?;
                return Ok(Value { t: Row(c), p: r.p });
            }
            ("+", Tuple(_), Tuple(_)) => {
                let mut types = self.elements(a.t);
                types.extend(self.elements(b.t));
                let (mut all, mut i) = (Vec::new(), 0);
                let p: Vec<_> = a.p.iter().chain(&b.p).copied().collect();
                for t in types {
                    let n = self.parts(t).len();
                    all.push(Value::new(t, &p[i..i + n]));
                    i += n;
                }
                return Ok(self.pack(n, &all));
            }
            ("*", Str | Bytes, t) if whole(t) => {
                let k = self.as_int(b, at)?;
                return self.lib("_repeat", &[a.clone(), k], at);
            }
            ("*", List(_), t) if whole(t) => {
                let k = self.as_int(b, at)?;
                return self.lib("_repeat_list", &[a.clone(), k], at);
            }
            ("*", t, Str | Bytes | List(_)) if whole(t) => return self.arith(op, b, a, at, n),
            ("-" | "&" | "|" | "^", Set(x), Set(_)) => {
                let r = self.empty(Set(x), 0);
                let keep = |v: &Value, w: &Value| {
                    let no = Value::new(Bool, &[Src::K(0)]);
                    [r.clone(), v.clone(), w.clone(), no]
                };
                if op == "&" {
                    self.lib("_both_sets", &[r.clone(), a.clone(), b.clone()], at)?;
                } else if op == "|" {
                    self.lib("_merge_set", &[r.clone(), a.clone()], at)?;
                    self.lib("_merge_set", &[r.clone(), b.clone()], at)?;
                } else {
                    self.lib("_keep_set", &keep(a, b), at)?;
                    if op == "^" {
                        self.lib("_keep_set", &keep(b, a), at)?;
                    }
                }
                return Ok(r);
            }
            (_, Mix(_), _) | (_, _, Mix(_)) => return self.mixed_arith(op, a, b, at, n),
            (_, x, y) if number(x) && number(y) => {}
            (_, x, y) => {
                let fix = match (op, x, y) {
                    ("+", Str, _) | ("+", _, Str) => ", use an f-string or str(...)",
                    _ => "",
                };
                let text = format!(
                    "{op} does not work for {} and {}{fix}",
                    self.show(x),
                    self.show(y)
                );
                return Err(at.err("E_TYPE", text));
            }
        }
        if op == "**" {
            return self.power(a, b, at);
        }
        if op == "/" || a.t == Float || b.t == Float {
            let x = self.coerce(a, Float, at).p[0];
            let y = self.coerce(b, Float, at).p[0];
            let r = match op {
                "+" => self.b.bin(Bin::Add, F64, x, y),
                "-" => self.b.bin(Bin::Sub, F64, x, y),
                "*" => self.b.bin(Bin::Mul, F64, x, y),
                "//" | "%" => {
                    self.check(Bin::Ne, F64, y, Src::K(0), "R_ZERO", at);
                    let name = if op == "%" {
                        "_float_rest"
                    } else {
                        "_float_floor"
                    };
                    return self.lib(name, &[x, y].map(|p| Value::new(Float, &[p])), at);
                }
                "/" => {
                    self.check(Bin::Ne, F64, y, Src::K(0), "R_ZERO", at);
                    let q = self.b.bin(Bin::Div, F64, x, y);
                    if a.t == Int && b.t == Int {
                        // Large numbers would be rounded twice.
                        let d = self.b.reg(F64);
                        let end = self.b.label();
                        let slow = self.b.label();
                        self.b.set(d, q);
                        for x in [a.p[0], b.p[0]] {
                            if matches!(x, Src::K(k) if k >> 53 == 0) {
                                continue;
                            }
                            let up = self.b.bin(Bin::Add, U64, x, Src::K(1 << 53));
                            self.b
                                .branch(Bin::Le, U64, up, Src::K(1 << 54), false, slow);
                        }
                        self.b.jump(end);
                        self.b.mark(slow);
                        let v = self.lib("_divide", &[a.clone(), b.clone()], at)?;
                        self.b.set(d, v.p[0]);
                        self.b.mark(end);
                        return Ok(Value::new(Float, &[Src::R(d)]));
                    }
                    q
                }
                _ => return self.wrong(at, "int", Float),
            };
            return Ok(Value::new(Float, &[r]));
        }
        if a.t == Wide || b.t == Wide || self.wide && !self.library_code() && self.grows(op, a, b) {
            return self.wide_arith(op, a, b, at);
        }
        if let (Bool, Bool, "&" | "|" | "^") = (a.t, b.t, op) {
            let r = self
                .b
                .bin(Bin::parse(op).unwrap(), Ty::Bool, a.p[0], b.p[0]);
            return Ok(Value::new(Bool, &[r]));
        }
        let t = if a.t == Nat || b.t == Nat { Nat } else { Int };
        let ty = if t == Nat { U64 } else { I64 };
        let conv = |p: &mut Self, v: &Value| match v.t {
            Bool => v.p[0],
            _ => p.coerce(v, t, at).p[0],
        };
        let (x, y) = (conv(self, a), conv(self, b));
        let r = match op {
            "+" | "-" | "*" => self.exactly(Bin::parse(op).unwrap(), ty, x, y, at),
            "//" | "%" => self.floored(op == "%", ty, x, y, at),
            "&" | "|" | "^" => self.b.bin(Bin::parse(op).unwrap(), ty, x, y),
            _ => {
                if !self.library_code() {
                    self.check(Bin::Ge, ty, y, Src::K(0), "R_SHIFT", at);
                }
                let most = Src::K(63);
                if op == ">>" {
                    let k = self.b.bin(Bin::Min, U64, y, most);
                    let k = if t == Nat { y } else { k };
                    if t == Nat {
                        self.limit(Bin::Le, U64, y, most, "R_SHIFT", at);
                    }
                    self.b.bin(Bin::Shr, ty, x, k)
                } else if self.library_code() {
                    self.b.bin(Bin::Shl, ty, x, y)
                } else {
                    let fine = self.b.label();
                    let d = self.b.reg(ty);
                    self.b.set(d, x);
                    self.b.branch(Bin::Eq, ty, x, Src::K(0), true, fine);
                    self.limit(Bin::Le, U64, y, most, "R_OVERFLOW", at);
                    let r = self.b.bin(Bin::Shl, ty, x, y);
                    let back = self.b.bin(Bin::Shr, ty, r, y);
                    self.limit(Bin::Eq, ty, back, x, "R_OVERFLOW", at);
                    self.b.set(d, r);
                    self.b.mark(fine);
                    Src::R(d)
                }
            }
        };
        Ok(Value::new(t, &[r]))
    }
    /// Both halves of an integer.
    fn broad(&mut self, v: &Value) -> [Src; 2] {
        match (v.t, v.p[0]) {
            (T::Wide, _) => [v.p[0], v.p[1]],
            (T::Int, Src::K(k)) => [v.p[0], Src::K((k as i64 >> 63) as u64)],
            (T::Int, x) => [x, self.b.bin(Bin::Shr, I64, x, Src::K(63))],
            (_, x) => [x, Src::K(0)],
        }
    }
    /// The halves as arguments for the library.
    pub fn halves(&mut self, v: &Value) -> Vec<Value> {
        let [low, high] = self.broad(v);
        vec![Value::new(T::Nat, &[low]), Value::new(T::Int, &[high])]
    }
    /// Keep results above 64 bits from now on.
    fn widen(&mut self) {
        if !self.wide && !self.library_code() {
            self.wide = true;
            self.changed = true;
        }
    }
    /// Whether the result of two smaller integers can need 128 bits. Counting
    /// in small steps never gets there.
    fn grows(&self, op: &str, a: &Value, b: &Value) -> bool {
        let small = |v: &Value| {
            v.t == T::Int && matches!(v.p[0], Src::K(k) if (k as i64).unsigned_abs() < 1 << 31)
        };
        match op {
            "+" | "-" if a.t != T::Nat && b.t != T::Nat => !small(a) && !small(b),
            "+" | "-" | "*" | "<<" => true,
            _ => (a.t == T::Nat) != (b.t == T::Nat),
        }
    }
    fn wide_arith(&mut self, op: &str, a: &Value, b: &Value, at: Span) -> Result<Value> {
        let zero = Src::K(0);
        let ([al, ah], [bl, bh]) = (self.broad(a), self.broad(b));
        let mut all = self.halves(a);
        let checked = |p: &mut Self, r: Value| {
            let [ok, low, high] = r.p[..] else {
                return p.zero(T::Wide);
            };
            p.limit(Bin::Ne, Ty::Bool, ok, zero, "R_OVERFLOW", at);
            Value::new(T::Wide, &[low, high])
        };
        Ok(match op {
            "+" | "-" => {
                let code = Bin::parse(op).unwrap();
                let low = self.b.bin(code, U64, al, bl);
                let (x, y) = if op == "+" { (low, al) } else { (al, bl) };
                let carry = self.b.bin(Bin::Lt, U64, x, y);
                let carry = self.b.convert(Ty::Bool, I64, carry);
                let high = self.b.bin(code, I64, ah, bh);
                let high = self.b.bin(code, I64, high, carry);
                let (p, q) = if op == "+" { (high, bh) } else { (bh, ah) };
                let first = self.b.bin(Bin::Xor, I64, ah, p);
                let second = self.b.bin(Bin::Xor, I64, high, q);
                let both = self.b.bin(Bin::And, I64, first, second);
                self.limit(Bin::Ge, I64, both, zero, "R_OVERFLOW", at);
                Value::new(T::Wide, &[low, high])
            }
            "*" => {
                all.extend(self.halves(b));
                let r = self.lib("_wide_times", &all, at)?;
                checked(self, r)
            }
            "//" | "%" => {
                let any = self.b.bin(Bin::Or, U64, bl, bh);
                self.check(Bin::Ne, U64, any, zero, "R_ZERO", at);
                all.extend(self.halves(b));
                let r = self.lib("_wide_divide", &all, at)?;
                match (op, b.t, &r.p[..]) {
                    ("%", T::Int | T::Nat, [_, _, low, _]) => Value::new(b.t, &[*low]),
                    ("%", _, [_, _, low, high]) | (_, _, [low, high, _, _]) => {
                        Value::new(T::Wide, &[*low, *high])
                    }
                    _ => self.zero(T::Wide),
                }
            }
            "&" | "|" | "^" => {
                let code = Bin::parse(op).unwrap();
                let low = self.b.bin(code, U64, al, bl);
                let high = self.b.bin(code, I64, ah, bh);
                Value::new(T::Wide, &[low, high])
            }
            _ => {
                self.check(Bin::Ge, I64, bh, zero, "R_SHIFT", at);
                let most = self.b.bin(Bin::Min, U64, bl, Src::K(128));
                let k = self.b.bin(Bin::Eq, I64, bh, zero);
                let k = self.pick(k, most, Src::K(128));
                all.push(Value::new(T::Int, &[k]));
                let left = op == "<<";
                let name = if left { "_wide_left" } else { "_wide_right" };
                let r = self.lib(name, &all, at)?;
                if left {
                    checked(self, r)
                } else {
                    Value {
                        t: T::Wide,
                        p: cut(&r, 0, 2),
                    }
                }
            }
        })
    }
    fn wide_power(&mut self, all: &[Value], at: Span) -> Result<Value> {
        let r = self.lib("_wide_power", all, at)?;
        let p = cut(&r, 0, 3);
        self.limit(Bin::Ne, Ty::Bool, p[0], Src::K(0), "R_OVERFLOW", at);
        Ok(Value::new(T::Wide, &p[1..]))
    }
    pub fn pick(&mut self, test: Src, yes: Src, no: Src) -> Src {
        let d = self.b.reg(I64);
        let end = self.b.label();
        self.b.set(d, yes);
        self.b.branch(Bin::Ne, Ty::Bool, test, Src::K(0), true, end);
        self.b.set(d, no);
        self.b.mark(end);
        Src::R(d)
    }
    /// Add, subtract or multiply, and stop if 64 bits are too few.
    pub fn exactly(&mut self, op: Bin, ty: Ty, x: Src, y: Src, at: Span) -> Src {
        if self.library_code() {
            return self.b.bin(op, ty, x, y);
        }
        if op == Bin::Mul {
            return self.b.product(ty, x, y, "R_OVERFLOW", at.start);
        }
        if ty == U64 {
            if op == Bin::Sub {
                self.limit(Bin::Ge, ty, x, y, "R_OVERFLOW", at);
                return self.b.bin(op, ty, x, y);
            }
            let r = self.b.bin(op, ty, x, y);
            self.limit(Bin::Ge, ty, r, y, "R_OVERFLOW", at);
            return r;
        }
        self.limit(op.exact(), ty, x, y, "R_OVERFLOW", at);
        self.b.bin(op, ty, x, y)
    }
    /// Division that rounds down, and the remainder that belongs to it.
    pub fn floored(&mut self, rest: bool, ty: Ty, x: Src, y: Src, at: Span) -> Src {
        let op = if rest { Bin::Rem } else { Bin::Div };
        if self.library_code() {
            return self.b.bin(op, ty, x, y);
        }
        self.check(Bin::Ne, ty, y, Src::K(0), "R_ZERO", at);
        if ty == U64 {
            return self.b.bin(op, ty, x, y);
        }
        if let Src::K(k) = y
            && (k as i64) > 0
            && k.is_power_of_two()
        {
            return if rest {
                self.b.bin(Bin::And, ty, x, Src::K(k - 1))
            } else {
                self.b
                    .bin(Bin::Shr, ty, x, Src::K(k.trailing_zeros().into()))
            };
        }
        let d = self.b.reg(ty);
        let (end, zero) = (self.b.label(), Src::K(0));
        if !matches!(y, Src::K(k) if k != u64::MAX) {
            // The quotient of the smallest number and -1 has 65 bits.
            let fine = self.b.label();
            self.b.branch(Bin::Ne, ty, y, Src::K(u64::MAX), true, fine);
            let r = if rest {
                zero
            } else {
                self.limit(Bin::Ne, ty, x, Src::K(1 << 63), "R_OVERFLOW", at);
                self.b.bin(Bin::Sub, ty, zero, x)
            };
            self.b.set(d, r);
            self.b.jump(end);
            self.b.mark(fine);
        }
        let r = self.b.bin(Bin::Rem, ty, x, y);
        let q = if rest {
            r
        } else {
            self.b.bin(Bin::Div, ty, x, y)
        };
        self.b.set(d, q);
        self.b.branch(Bin::Eq, ty, r, zero, true, end);
        let signs = self.b.bin(Bin::Xor, ty, r, y);
        self.b.branch(Bin::Ge, ty, signs, zero, true, end);
        let fixed = if rest {
            self.b.bin(Bin::Add, ty, r, y)
        } else {
            self.b.bin(Bin::Sub, ty, q, Src::K(1))
        };
        self.b.set(d, fixed);
        self.b.mark(end);
        Src::R(d)
    }
    fn power(&mut self, a: &Value, b: &Value, at: Span) -> Result<Value> {
        if b.t == T::Float {
            let x = self.coerce(a, T::Float, at);
            if b.p[0] == Src::K(0.5f64.to_bits()) {
                return Ok(self.square_root(&x, at));
            }
            let (zero, down) = (Src::K(0), b.p[0]);
            let zero = self.b.bin(Bin::Eq, F64, x.p[0], zero);
            let down = self.b.bin(Bin::Lt, F64, down, Src::K(0));
            let pole = self.b.bin(Bin::And, Ty::Bool, zero, down);
            self.check(Bin::Eq, Ty::Bool, pole, Src::K(0), "R_ZERO", at);
            return self.real("_pow", &[x, b.clone()], at);
        }
        if let (T::Int, Src::K(k)) = (b.t, b.p[0])
            && (k as i64) < 0
            && a.t != T::Float
        {
            let x = self.coerce(a, T::Float, at);
            return self.float_power(x.p[0], b.p[0], at);
        }
        if a.t == T::Wide || self.wide && matches!(a.t, T::Int | T::Nat) {
            let y = self.as_int(b, at)?;
            self.limit(Bin::Ge, I64, y.p[0], Src::K(0), "R_POWER", at);
            let mut all = self.halves(a);
            all.push(y);
            return self.wide_power(&all, at);
        }
        let t = if a.t == T::Bool { T::Int } else { a.t };
        let (x, y) = (Value::new(t, &a.p), self.as_int(b, at)?.p[0]);
        let ty = match t {
            T::Float => F64,
            T::Nat => U64,
            _ => I64,
        };
        if y == Src::K(2) {
            let r = match t {
                T::Float => self.b.bin(Bin::Mul, F64, x.p[0], x.p[0]),
                _ => self.exactly(Bin::Mul, ty, x.p[0], x.p[0], at),
            };
            if t == T::Float {
                self.still_finite(x.p[0], r, at);
            }
            return Ok(Value::new(t, &[r]));
        }
        if t == T::Float {
            return self.float_power(x.p[0], y, at);
        }
        self.limit(Bin::Ge, I64, y, Src::K(0), "R_POWER", at);
        let regs = self.fresh(t);
        let (r, base) = (regs[0], self.fresh(t)[0]);
        let k = self.b.reg(I64);
        let (head, skip, end) = (self.b.label(), self.b.label(), self.b.label());
        self.b.set(r, Src::K(1));
        self.b.set(base, x.p[0]);
        self.b.set(k, y);
        self.b.branch(Bin::Eq, I64, y, Src::K(0), true, end);
        self.b.mark(head);
        let odd = self.b.bin(Bin::And, I64, Src::R(k), Src::K(1));
        self.b.branch(Bin::Eq, I64, odd, Src::K(0), true, skip);
        let v = self.exactly(Bin::Mul, ty, Src::R(r), Src::R(base), at);
        self.b.set(r, v);
        self.b.mark(skip);
        let half = self.b.bin(Bin::Shr, I64, Src::R(k), Src::K(1));
        self.b.set(k, half);
        self.b.branch(Bin::Eq, I64, half, Src::K(0), true, end);
        let v = self.exactly(Bin::Mul, ty, Src::R(base), Src::R(base), at);
        self.b.set(base, v);
        self.b.jump(head);
        self.b.mark(end);
        Ok(Value::new(t, &[Src::R(r)]))
    }
    fn float_power(&mut self, x: Src, y: Src, at: Span) -> Result<Value> {
        let negative = self.b.bin(Bin::Lt, I64, y, Src::K(0));
        let zero = self.b.bin(Bin::Eq, F64, x, Src::K(0));
        let pole = self.b.bin(Bin::And, Ty::Bool, negative, zero);
        self.check(Bin::Eq, Ty::Bool, pole, Src::K(0), "R_ZERO", at);
        let args = [
            Value::new(T::Float, &[x]),
            Value::new(T::Int, &[self.magnitude(y)]),
            Value::new(T::Bool, &[negative]),
        ];
        let r = self.lib("_float_power", &args, at)?;
        self.still_finite(x, r.p[0], at);
        Ok(r)
    }
    /// A finite number must not become infinite.
    pub fn still_finite(&mut self, x: Src, r: Src, at: Span) {
        let sub = Bin::Sub;
        let a = self.b.bin(sub, F64, x, x);
        let b = self.b.bin(sub, F64, r, r);
        let fine = self.b.bin(Bin::Eq, F64, b, Src::K(0));
        let before = self.b.bin(Bin::Ne, F64, a, Src::K(0));
        let fine = self.b.bin(Bin::Or, Ty::Bool, fine, before);
        self.check(Bin::Ne, Ty::Bool, fine, Src::K(0), "R_LARGE", at);
    }
    pub fn magnitude(&mut self, v: Src) -> Src {
        if let Src::K(k) = v {
            return Src::K((k as i64).unsigned_abs());
        }
        let d = self.b.reg(I64);
        self.b.ops.push(Op::Un {
            op: Un::Abs,
            ty: I64,
            d,
            a: v,
        });
        Src::R(d)
    }
    pub fn square_root(&mut self, x: &Value, at: Span) -> Value {
        self.check(Bin::Ge, F64, x.p[0], Src::K(0), "R_VALUE", at);
        let d = self.b.reg(F64);
        let a = x.p[0];
        self.b.ops.push(Op::Un {
            op: Un::Sqrt,
            ty: F64,
            d,
            a,
        });
        Value::new(T::Float, &[Src::R(d)])
    }

    // Containers.
    /// Bytes of one element of a list.
    pub fn stride(&self, c: Cell) -> u64 {
        if self.thin(c) {
            return 1;
        }
        8 * self.parts(self.of(c)).len() as u64
    }
    pub fn empty(&mut self, t: T, room: u64) -> Value {
        let zero = Src::K(0);
        let head = self.alloc(Src::K(if matches!(t, T::List(_)) { 32 } else { 40 }));
        let v = Value::new(t, &[head]);
        match t {
            T::List(c) => {
                let size = self.stride(c);
                let data = if room * size > 0 {
                    self.alloc(Src::K(room * size))
                } else {
                    zero
                };
                self.store_word(head, 0, data);
                self.store_word(head, 1, zero);
                self.store_word(head, 2, Src::K(room));
                self.store_word(head, 3, zero);
            }
            _ => {
                for i in 0..4 {
                    let part = self.alloc(Src::K(32));
                    for k in 0..4 {
                        self.store_word(part, k, zero);
                    }
                    self.store_word(head, i, part);
                }
                self.store_word(head, 4, zero);
            }
        }
        v
    }
    pub fn alloc(&mut self, bytes: Src) -> Src {
        let n = Value::new(T::Int, &[bytes]);
        self.lib("_alloc", &[n], Span::default())
            .map_or(Src::K(0), |v| v.p[0])
    }
    /// A part of a dict as a list: 0 keys, 1 values, 2 hashes, 3 index.
    pub fn column(&mut self, d: &Value, i: u64) -> Value {
        let c = match (d.t, i) {
            (T::Dict(k, ..) | T::Set(k), 0) => k,
            (T::Dict(_, v, _), 1) => v,
            _ => self.int_cell,
        };
        let p = self.load_word(U64, d.p[0], Src::K(i));
        Value::new(T::List(c), &[p])
    }
    /// A promise to the optimizer that a number is not negative.
    fn natural(&mut self, n: Src) -> Src {
        if self.library_code() {
            n
        } else {
            let d = self.b.reg(U64);
            let (op, ty) = (Un::Natural, U64);
            self.b.ops.push(Op::Un { op, ty, d, a: n });
            Src::R(d)
        }
    }
    pub fn length(&mut self, v: &Value) -> Src {
        match v.t {
            T::Str | T::Bytes => self.natural(v.p[1]),
            T::List(_) | T::Row(_) | T::Set(_) | T::Dict(..) => {
                let at = if matches!(v.t, T::List(_) | T::Row(_)) {
                    1
                } else {
                    4
                };
                let n = self.load_word(U64, v.p[0], Src::K(at));
                self.natural(n)
            }
            T::Tuple(_) | T::Fixed(_) => Src::K(self.elements(v.t).len() as u64),
            _ => Src::K(0),
        }
    }
    /// How a part of an element is stored. Numbers never look like the words
    /// of an object, so the optimizer knows that they are apart.
    fn stored(ty: Ty) -> Ty {
        match ty {
            I64 | F64 => ty,
            _ => U64,
        }
    }
    /// The element at an index that is in range.
    pub fn element(&mut self, list: &Value, i: Src) -> Value {
        let T::List(c) = list.t else {
            return self.any();
        };
        let t = self.of(c);
        let data = self.load_word(U64, list.p[0], Src::K(0));
        let types = self.parts(t);
        if self.thin(c) {
            let ty = if t == T::Bool { Ty::Bool } else { BYTE };
            let v = self.b.load(ty, data, i);
            return Value::new(t, &[v]);
        }
        let first = self.b.bin(Bin::Mul, U64, i, Src::K(types.len() as u64));
        let mut p = Vec::new();
        for (k, ty) in types.into_iter().enumerate() {
            let at = self.b.bin(Bin::Add, U64, first, Src::K(k as u64));
            let d = self.b.reg(ty);
            let (ty, base, i) = (Self::stored(ty), data, at);
            self.b.ops.push(Op::Load { ty, d, base, i });
            p.push(Src::R(d));
        }
        Value { t, p }
    }
    pub fn set_element(&mut self, list: &Value, i: Src, v: &Value, at: Span) -> Result<()> {
        let T::List(c) = list.t else { return Ok(()) };
        let v = self.settle(c, v, at)?;
        self.place(list, c, i, &v);
        Ok(())
    }
    /// Store a value that fits.
    fn place(&mut self, list: &Value, c: Cell, i: Src, v: &Value) {
        let data = self.load_word(U64, list.p[0], Src::K(0));
        if self.thin(c) {
            let ty = if v.t == T::Bool { Ty::Bool } else { BYTE };
            self.b.store(ty, data, i, v.p[0]);
            return;
        }
        let first = self.b.bin(Bin::Mul, U64, i, Src::K(v.p.len() as u64));
        let types = self.parts(v.t);
        for (k, (s, ty)) in v.p.iter().zip(types).enumerate() {
            let at = self.b.bin(Bin::Add, U64, first, Src::K(k as u64));
            self.b.store(Self::stored(ty), data, at, *s);
        }
    }
    /// A value as the element of a list, which learns its type.
    pub fn settle(&mut self, c: Cell, v: &Value, at: Span) -> Result<Value> {
        if self.array(c) {
            let v = self.as_int(v, at)?;
            if !self.tiny(&v) && !self.library_code() {
                self.check(Bin::Le, U64, v.p[0], Src::K(255), "R_VALUE", at);
            }
            return Ok(v);
        }
        if self.tiny(v) {
            self.lay(c, v.t, at)?;
        } else {
            self.merge(c, v.t, "an element", at)?;
        }
        Ok(self.coerce(v, self.of(c), at))
    }
    /// Make room for `n` elements in all.
    pub fn reserve(&mut self, list: &Value, n: Src) -> Result<()> {
        let T::List(c) = list.t else { return Ok(()) };
        let size = self.stride(c);
        let cap = self.load_word(U64, list.p[0], Src::K(2));
        let fine = self.b.label();
        self.b.branch(Bin::Le, I64, n, cap, true, fine);
        let ints = [list.p[0], n, Src::K(size)].map(|p| Value::new(T::Int, &[p]));
        self.lib("_room", &ints, Span::default())?;
        self.b.mark(fine);
        Ok(())
    }
    pub fn append(&mut self, list: &Value, v: &Value, at: Span) -> Result<()> {
        let T::List(c) = list.t else { return Ok(()) };
        let v = &self.settle(c, v, at)?;
        let n = self.length(list);
        let more = self.b.bin(Bin::Add, U64, n, Src::K(1));
        self.reserve(list, more)?;
        self.store_word(list.p[0], 1, more);
        self.place(list, c, n, v);
        Ok(())
    }
    /// Put a value into a list or a set.
    pub fn add(&mut self, c: &Value, v: &Value, at: Span) -> Result<()> {
        match c.t {
            T::Set(k) => {
                self.merge(k, v.t, "an element", at)?;
                let v = self.coerce(v, self.of(k), at);
                self.lib("_slot", &[c.clone(), v], at)?;
                Ok(())
            }
            _ => self.append(c, v, at),
        }
    }
    /// A list with the same elements, or the list itself.
    pub fn list_of(&mut self, v: &Value, at: Span) -> Result<Value> {
        let v = self.unwrap(v, at);
        let v = self.solo(&v, mix::STR | mix::BYTES, "R_TYPE", at);
        match v.t {
            T::List(_) => Ok(v),
            T::Row(c) => Ok(Value::new(T::List(c), &v.p)),
            T::Fixed(_) => {
                let v = self.peek(&v);
                self.list_of(&v, at)
            }
            T::Str | T::Bytes => self.lib("_chars", &[v], at),
            T::Set(_) | T::Dict(..) => self.lib("_live_keys", &[v], at),
            T::Any => {
                let c = self.spot(at, "nothing");
                Ok(self.zero(T::List(c)))
            }
            T::Tuple(_) => {
                let c = self.spot(at, "tuple");
                let types = self.elements(v.t);
                let list = self.empty(T::List(c), types.len() as u64);
                let mut i = 0;
                for t in types {
                    let n = self.parts(t).len();
                    let x = Value::new(t, &cut(&v, i, n));
                    i += n;
                    self.append(&list, &x, at)?;
                }
                Ok(list)
            }
            t => self.wrong(at, "a list", t),
        }
    }
    /// A cell for a position in the source.
    pub fn spot(&mut self, at: Span, name: &'a str) -> Cell {
        let key = (self.me, usize::MAX - at.start as usize, name);
        if let Some(c) = self.named.get(&key) {
            return *c;
        }
        let c = self.cell(T::Any);
        self.named.insert(key, c);
        c
    }
    /// A checked position, counted from the end when it is negative.
    pub fn place_of(&mut self, n: Src, i: &Value, at: Span) -> Result<Src> {
        let i = self.as_int(i, at)?.p[0];
        if self.library_code() {
            return Ok(i);
        }
        if let Src::K(k) = i {
            if k as i64 >= 0 {
                self.check(Bin::Lt, U64, i, n, "R_BOUNDS", at);
                return Ok(i);
            }
            let back = Src::K((k as i64).unsigned_abs());
            self.check(Bin::Ge, U64, n, back, "R_BOUNDS", at);
            return Ok(self.b.bin(Bin::Sub, U64, n, back));
        }
        // Without a jump, the same index later needs no work.
        let sign = self.b.bin(Bin::Shr, I64, i, Src::K(63));
        let back = self.b.bin(Bin::And, U64, sign, n);
        let d = self.b.bin(Bin::Add, U64, i, back);
        self.check(Bin::Lt, U64, d, n, "R_BOUNDS", at);
        Ok(d)
    }
    fn index(&mut self, c: &'a Node<'a>, i: &'a Node<'a>, n: &'a Node<'a>) -> Result<Value> {
        let base = self.load_at(c)?;
        self.index_of(&base, i, n)
    }
    pub fn index_of(&mut self, base: &Value, i: &'a Node<'a>, n: &'a Node<'a>) -> Result<Value> {
        if let T::Found(_) = base.t {
            return self.found_at(base, i, n);
        }
        if let T::Tuple(_) = base.t {
            let types = self.elements(base.t);
            let Some(k) = self.constant(i) else {
                let (base, i) = (self.keep_over(base, i), self.whole(i)?);
                let len = Src::K(types.len() as u64);
                let k = self.place_of(len, &i, n.span)?;
                if types.iter().all(|t| *t == types[0]) {
                    return Ok(self.pick_one(&base, types[0], k));
                }
                let list = self.list_of(&base, n.span)?;
                return Ok(self.element(&list, k));
            };
            let k = if k < 0 { k + types.len() as i128 } else { k };
            if !(0..types.len() as i128).contains(&k) {
                let text = format!("{} has no value {k}", self.show(base.t));
                return Err(i.span.err("E_BOUNDS", text));
            }
            let mut from = 0;
            for t in &types[..k as usize] {
                from += self.parts(*t).len();
            }
            let t = types[k as usize];
            let size = self.parts(t).len();
            return Ok(Value::new(t, &cut(base, from, size)));
        }
        let base = self.keep_over(base, i);
        let i = self.expr(i)?;
        self.item(&base, &i, n.span)
    }
    /// An element of a tuple whose elements have one type, by way of storage
    /// that the next such access uses again.
    fn pick_one(&mut self, v: &Value, t: T, k: Src) -> Value {
        let at = self.scratch(v.p.len());
        let data = self.word(at.into());
        for (i, x) in v.p.iter().enumerate() {
            self.store_word(data, i as u64, *x);
        }
        let types = self.parts(t);
        let first = self.b.bin(Bin::Mul, U64, k, Src::K(types.len() as u64));
        let mut p = Vec::new();
        for (i, ty) in types.into_iter().enumerate() {
            let at = self.b.bin(Bin::Add, U64, first, Src::K(i as u64));
            p.push(self.load_word(ty, data, at));
        }
        Value { t, p }
    }
    /// The element of a container at an index or a key.
    pub fn item(&mut self, c: &Value, i: &Value, at: Span) -> Result<Value> {
        let c = &self.solo(c, mix::STR | mix::BYTES, "R_TYPE", at);
        match c.t {
            T::Any => Ok(self.any()),
            T::Row(_) => {
                let list = self.list_of(c, at)?;
                self.item(&list, i, at)
            }
            T::Found(_) => Err(at.err("E_PLAIN", "the index of a match must be a literal")),
            T::Fixed(_) => {
                let (_, t, first) = self.slot(c.t, i.p[0], at)?;
                let types = self.parts(t);
                let p = self.fetch(c.p[0], first, types);
                Ok(Value { t, p })
            }
            T::List(_) => {
                let n = self.length(c);
                let i = self.place_of(n, i, at)?;
                Ok(self.element(c, i))
            }
            T::Str | T::Bytes => {
                let i = self.place_of(c.p[1], i, at)?;
                if c.t == T::Bytes {
                    let v = self.b.load(BYTE, c.p[0], i);
                    return Ok(Value::new(T::Int, &[v]));
                }
                let p = self.b.bin(Bin::Add, U64, c.p[0], i);
                Ok(Value::new(T::Str, &[p, Src::K(1)]))
            }
            T::Dict(k, values, kind) => {
                let makes = !matches!(kind, 0 | 2);
                if makes {
                    self.merge(k, i.t, "a key", at)?;
                }
                let t = self.of(k);
                if !self.kin(i.t, t) {
                    return self.wrong(at, &format!("a key of type {}", self.show(t)), i.t);
                }
                let e = if makes {
                    let key = self.coerce(i, t, at);
                    self.lib("_slot", &[c.clone(), key], at)?.p[0]
                } else {
                    self.seek(c, i, at)?
                };
                let list = self.column(c, 1);
                if kind == 2 {
                    // A counter answers zero and stays as it is.
                    let t = self.of(values);
                    let out = self.fresh(t);
                    let end = self.b.label();
                    let zero = self.zero(t);
                    self.hold(&out, &zero);
                    self.b.branch(Bin::Lt, I64, e, Src::K(0), true, end);
                    let v = self.element(&list, e);
                    self.hold(&out, &v);
                    self.b.mark(end);
                    let p = out.into_iter().map(Src::R).collect();
                    return Ok(Value { t, p });
                }
                if kind == 0 {
                    self.check(Bin::Ge, I64, e, Src::K(0), "R_KEY", at);
                }
                Ok(self.element(&list, e))
            }
            t => self.wrong(at, "a list, dict or str", t),
        }
    }
    pub fn set_item(&mut self, c: &Value, i: &Value, v: &Value, at: Span) -> Result<()> {
        let c = self.unwrap(c, at);
        match c.t {
            T::Any => Ok(()),
            T::List(_) => {
                let n = self.length(&c);
                let i = self.place_of(n, i, at)?;
                self.set_element(&c, i, v, at)
            }
            T::Dict(k, values, _) => {
                self.merge(k, i.t, "a key", at)?;
                self.merge(values, v.t, "a value", at)?;
                let key = self.coerce(i, self.of(k), at);
                let e = self.lib("_slot", &[c.clone(), key], at)?.p[0];
                let values = self.column(&c, 1);
                self.set_element(&values, e, v, at)
            }
            T::Fixed(id) => {
                let (k, _, _) = self.slot(c.t, i.p[0], at)?;
                let cell = self.tuples[id as usize][k];
                self.merge(cell, v.t, "a value", at)?;
                let v = self.coerce(v, self.of(cell), at);
                let (_, _, first) = self.slot(c.t, i.p[0], at)?;
                self.fill(&c, first, &v);
                Ok(())
            }
            T::Str => self.wrong(at, "a list, a str cannot change", c.t),
            t => self.wrong(at, "a list or dict", t),
        }
    }
    pub fn remove(&mut self, c: &'a Node<'a>, i: &'a Node<'a>, at: Span) -> Result<()> {
        let c = self.load_at(c)?;
        let i = self.expr(i)?;
        match c.t {
            T::List(_) => {
                let n = self.length(&c);
                let i = self.place_of(n, &i, at)?;
                self.lib("_drop", &[c, Value::new(T::Int, &[i])], at)?;
            }
            T::Dict(k, ..) => {
                let key = self.coerce(&i, self.of(k), at);
                let e = self.lib("_find_key", &[c.clone(), key], at)?;
                self.check(Bin::Ge, I64, e.p[0], Src::K(0), "R_KEY", at);
                self.lib("_forget", &[c, e], at)?;
            }
            T::Any => {}
            t => return self.wrong(at, "a list or dict", t),
        }
        Ok(())
    }
    pub fn update(
        &mut self,
        op: &str,
        target: &'a Node<'a>,
        value: &'a Node<'a>,
        at: Span,
    ) -> Result<()> {
        if let Ok(("index", [c, i])) = target.call() {
            let c = self.load_at(c)?;
            let c = self.keep(&c);
            let i = self.expr(i)?;
            let i = self.keep(&i);
            let old = self.item(&c, &i, target.span)?;
            let v = self.load_at(value)?;
            if self.grow(op, &old, &v, at)? {
                return Ok(());
            }
            let old = self.unwrap(&old, at);
            let v = self.arith(op, &old, &v, value.span, target)?;
            return self.set_item(&c, &i, &v, at);
        }
        let old = self.expr(target)?;
        let old = self.keep_over(&old, value);
        let v = self.load_at(value)?;
        if self.grow(op, &old, &v, at)? {
            return Ok(());
        }
        let old = self.unwrap(&old, at);
        let v = self.arith(op, &old, &v, value.span, target)?;
        self.assign(target, &v)
    }
    /// An update that changes the object itself.
    fn grow(&mut self, op: &str, old: &Value, v: &Value, at: Span) -> Result<bool> {
        match (op, old.t) {
            ("+", T::List(_)) => {
                self.extend(old, v, at)?;
            }
            ("|", T::Set(k)) if matches!(v.t, T::Set(_)) => {
                let T::Set(k2) = v.t else { unreachable!() };
                self.merge(k, self.of(k2), "an element", at)?;
                self.lib("_merge_set", &[old.clone(), v.clone()], at)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    pub fn extend(&mut self, list: &Value, more: &Value, at: Span) -> Result<()> {
        let T::List(c) = list.t else { return Ok(()) };
        let more = self.supply(c, more, at)?;
        self.lib("_extend", &[list.clone(), more], at)?;
        Ok(())
    }

    // Slices.
    pub fn bound(&mut self, n: &'a Node<'a>, len: Src, missing: Src) -> Result<Src> {
        if n.is("_") || n.is("None") {
            return Ok(missing);
        }
        let v = self.whole(n)?.p[0];
        if self.library_code() {
            return Ok(v);
        }
        if let Src::K(k) = v {
            if k as i64 >= 0 {
                return Ok(self.b.bin(Bin::Min, I64, v, len));
            }
            let at = self.b.bin(Bin::Add, I64, len, v);
            return Ok(self.b.bin(Bin::Max, I64, at, Src::K(0)));
        }
        let d = self.b.reg(I64);
        let fine = self.b.label();
        self.b.set(d, v);
        self.b.branch(Bin::Ge, I64, v, Src::K(0), true, fine);
        let at = self.b.bin(Bin::Add, I64, len, v);
        let at = self.b.bin(Bin::Max, I64, at, Src::K(0));
        self.b.set(d, at);
        self.b.mark(fine);
        Ok(self.b.bin(Bin::Min, I64, Src::R(d), len))
    }
    /// Both ends of a slice, in order and inside the sequence.
    fn range(&mut self, len: Src, from: &'a Node<'a>, to: &'a Node<'a>) -> Result<(Src, Src)> {
        let lo = self.bound(from, len, Src::K(0))?;
        let hi = self.bound(to, len, len)?;
        if self.library_code() || lo == Src::K(0) {
            return Ok((lo, hi));
        }
        Ok((lo, self.b.bin(Bin::Max, I64, lo, hi)))
    }
    /// First index, step and count of a slice with a step.
    fn steps(
        &mut self,
        len: Src,
        from: &'a Node<'a>,
        to: &'a Node<'a>,
        step: &'a Node<'a>,
    ) -> Result<[Value; 3]> {
        let mut args = vec![Value::new(T::Int, &[len])];
        for n in [from, to] {
            let given = !(n.is("_") || n.is("None"));
            args.push(Value::new(T::Bool, &[Src::K(given.into())]));
            args.push(if given { self.whole(n)? } else { Self::int(0) });
        }
        let by = self.whole(step)?;
        self.check(Bin::Ne, I64, by.p[0], Src::K(0), "R_VALUE", step.span);
        args.push(by.clone());
        let r = self.lib("_stride", &args, step.span)?;
        let part = |i: usize| Value::new(T::Int, &[r.p.get(i).copied().unwrap_or(Src::K(0))]);
        Ok([part(0), by, part(1)])
    }
    pub fn slice(
        &mut self,
        c: &Value,
        from: &'a Node<'a>,
        to: &'a Node<'a>,
        step: Option<&'a Node<'a>>,
        at: Span,
    ) -> Result<Value> {
        let c = &self.solo(c, mix::STR | mix::BYTES, "R_TYPE", at);
        let text = matches!(c.t, T::Str | T::Bytes);
        if c.t == T::Any {
            return Ok(self.any());
        }
        if let T::Tuple(_) | T::Row(_) = c.t {
            return self.tuple_slice(c, from, to, step, at);
        }
        if !text && !matches!(c.t, T::List(_)) {
            return self.wrong(at, "a list or str", c.t);
        }
        let len = self.length(c);
        if let Some(step) = step.filter(|s| !s.is("_") && !s.is("1")) {
            let [a, by, n] = self.steps(len, from, to, step)?;
            let name = if text { "_take_text" } else { "_take" };
            return self.lib(name, &[c.clone(), a, by, n], at);
        }
        let (lo, hi) = self.range(len, from, to)?;
        if text {
            let p = self.b.bin(Bin::Add, U64, c.p[0], lo);
            let n = self.b.bin(Bin::Sub, U64, hi, lo);
            return Ok(Value::new(c.t, &[p, n]));
        }
        self.part_of(c, lo, hi, at)
    }
    fn tuple_slice(
        &mut self,
        c: &Value,
        from: &'a Node<'a>,
        to: &'a Node<'a>,
        step: Option<&'a Node<'a>>,
        at: Span,
    ) -> Result<Value> {
        let types = self.elements(c.t);
        let len = types.len() as i128;
        let bound = |p: &Self, n: &Node, other: i128| {
            if n.is("_") {
                return Some(other);
            }
            let k = p.constant(n)?;
            Some(if k < 0 { (k + len).max(0) } else { k.min(len) })
        };
        if let (T::Tuple(_), None, Some(a), Some(b)) =
            (c.t, step, bound(self, from, 0), bound(self, to, len))
        {
            let (mut i, mut all) = (0, Vec::new());
            for (k, t) in types.into_iter().enumerate() {
                let n = self.parts(t).len();
                if (a..b).contains(&(k as i128)) {
                    all.push(Value::new(t, &cut(c, i, n)));
                }
                i += n;
            }
            return Ok(self.pack(from, &all));
        }
        let list = self.list_of(c, at)?;
        let r = self.slice(&list, from, to, step, at)?;
        let T::List(k) = r.t else { return Ok(r) };
        Ok(Value {
            t: T::Row(k),
            p: r.p,
        })
    }
    pub fn part_of(&mut self, list: &Value, lo: Src, hi: Src, at: Span) -> Result<Value> {
        let [lo, hi] = [lo, hi].map(|p| Value::new(T::Int, &[p]));
        self.lib("_part", &[list.clone(), lo, hi], at)
    }
    /// `c[from:to:step] = [x] * m` without the list on the right.
    pub fn fill_slice(&mut self, target: &'a Node<'a>, value: &'a Node<'a>) -> Result<bool> {
        let Ok(("slice", [c, from, to, step])) = target.call() else {
            return Ok(false);
        };
        if step.is("_") || step.is("1") {
            return Ok(false);
        }
        let (x, m, count) = match value.call() {
            Ok(("*", [list, count])) => {
                let x = match list.call() {
                    Ok(("list", [x])) if !matches!(x.call(), Ok(("*", [_]))) => {
                        let x = self.expr(x)?;
                        self.keep(&x)
                    }
                    Ok(("bytes", [text])) => match &text.form {
                        Form::Text(s) if s.chars().count() == 1 => {
                            Self::int(s.chars().next().map_or(0, |c| i64::from(u32::from(c))))
                        }
                        _ => return Ok(false),
                    },
                    _ => return Ok(false),
                };
                (x, self.load_at(count)?, count)
            }
            // So many zeros, unless it is a copy of other bytes.
            Ok(("call", [f, count]))
                if (f.is("bytes") || f.is("bytearray")) && self.callee(f.atom()?).is_none() =>
            {
                let m = self.load_at(count)?;
                if !matches!(m.t, T::Int | T::Nat | T::Bool) {
                    let v = self.view(&m, count.span)?;
                    self.set_slice(c, from, to, Some(step), &v, target.span)?;
                    return Ok(true);
                }
                (Self::int(0), m, count)
            }
            _ => return Ok(false),
        };
        let m = self.as_int(&m, count.span)?.p[0];
        let m = self.b.bin(Bin::Max, I64, m, Src::K(0));
        let at = target.span;
        let c = self.load_at(c)?;
        let T::List(cell) = c.t else {
            return if c.t == T::Any {
                Ok(true)
            } else {
                self.wrong(at, "a list", c.t)
            };
        };
        let x = self.settle(cell, &x, at)?;
        let len = self.length(&c);
        let [a, by, n] = self.steps(len, from, to, step)?;
        self.check(Bin::Eq, U64, n.p[0], m, "R_VALUE", at);
        self.lib("_paint", &[c, a, by, n, x], at)?;
        Ok(true)
    }
    pub fn set_slice(
        &mut self,
        c: &'a Node<'a>,
        from: &'a Node<'a>,
        to: &'a Node<'a>,
        step: Option<&'a Node<'a>>,
        v: &Value,
        at: Span,
    ) -> Result<()> {
        let c = self.load_at(c)?;
        let T::List(cell) = c.t else {
            return if c.t == T::Any {
                Ok(())
            } else {
                self.wrong(at, "a list", c.t)
            };
        };
        let v = self.supply(cell, v, at)?;
        let len = self.length(&c);
        if let Some(step) = step.filter(|s| !s.is("_") && !s.is("1")) {
            let [a, by, n] = self.steps(len, from, to, step)?;
            let m = self.length(&v);
            self.check(Bin::Eq, U64, n.p[0], m, "R_VALUE", at);
            self.lib("_store", &[c, a, by, v], at)?;
            return Ok(());
        }
        let (lo, hi) = self.range(len, from, to)?;
        let [lo, hi] = [lo, hi].map(|p| Value::new(T::Int, &[p]));
        self.lib("_splice", &[c, lo, hi, v], at)?;
        Ok(())
    }

    // Annotations.
    /// Whether a value has one of some types. Only an exact test tells a bool
    /// from an int.
    pub fn is_type(&mut self, v: &Value, names: &'a [Node<'a>], exact: bool) -> Src {
        let (tag, v) = self.opened(v);
        let (mut same, mut kinds) = (false, 0);
        for t in names {
            let want = self.annotation(t);
            same |= t.is("tuple") && matches!(v.t, T::Tuple(_) | T::Row(_));
            same |= match (want, v.t) {
                (T::List(a), T::List(b)) => {
                    self.queue(a) == self.queue(b) && self.array(a) == self.array(b)
                }
                (T::List(_), T::Fixed(_)) => true,
                (a, b) => std::mem::discriminant(&a) == std::mem::discriminant(&b),
            };
            kinds |= self.mask(want);
            if want == T::Int && !exact {
                kinds |= mix::BOOL;
            }
        }
        let r = match same {
            true => Src::K(1),
            false => self.is_kind(&v, kinds),
        };
        self.b.bin(Bin::And, Ty::Bool, tag, r)
    }
    /// The type that an annotation names. What it leaves open stays open.
    pub fn annotation(&mut self, n: &'a Node<'a>) -> T {
        if let Ok(s) = n.atom() {
            return match s {
                "int" => T::Int,
                "u64" => T::Nat,
                "float" => T::Float,
                "bool" => T::Bool,
                "str" => T::Str,
                "bytes" => T::Bytes,
                "None" => T::None,
                "deque" => {
                    let c = self.cell_at(n, "");
                    self.queues.insert(c);
                    T::List(c)
                }
                "list" | "List" => T::List(self.cell_at(n, "")),
                "bytearray" => self.array_type(n, ""),
                "set" | "Set" => T::Set(self.cell_at(n, "")),
                "dict" | "Dict" | "defaultdict" | "Counter" => {
                    let kind = u8::from(s == "defaultdict") + 2 * u8::from(s == "Counter");
                    T::Dict(self.cell_at(n, "key"), self.cell_at(n, "value"), kind)
                }
                _ => T::Any,
            };
        }
        match n.call() {
            Ok(("index", [base, args])) => {
                let items = match args.call() {
                    Ok(("tuple", items)) => items,
                    _ => std::slice::from_ref(args),
                };
                if base.is("tuple") || base.is("Tuple") {
                    if items.iter().any(|n| n.is("...")) {
                        let c = self.cell_at(n, "");
                        let t = self.annotation(&items[0]);
                        self.join(c, t);
                        return T::Row(c);
                    }
                    let types: Vec<_> = items.iter().map(|n| self.annotation(n)).collect();
                    return self.tuple_at(n, &types);
                }
                if base.is("Union") {
                    let c = self.cell_at(n, "");
                    for n in items {
                        let t = self.annotation(n);
                        self.join(c, t);
                    }
                    return self.of(c);
                }
                if base.is("Optional") {
                    let inner = self.annotation(&items[0]);
                    let c = self.cell_at(n, "");
                    self.join(c, inner);
                    return T::Opt(c);
                }
                let t = self.annotation(base);
                let cells = match t {
                    T::List(c) | T::Set(c) => vec![c],
                    T::Dict(k, v, _) => vec![k, v],
                    _ => vec![],
                };
                for (c, n) in cells.into_iter().zip(items) {
                    let t = self.annotation(n);
                    self.join_small(c, t);
                }
                t
            }
            Ok(("|", [a, b])) => {
                let c = self.cell_at(n, "");
                for n in [a, b] {
                    let t = self.annotation(n);
                    self.join(c, t);
                }
                self.of(c)
            }
            Ok((".", [_, name])) => self.annotation(name),
            _ => T::Any,
        }
    }
}

fn integer(s: &str) -> Option<i128> {
    let text = s.replace('_', "");
    let radix = match text.get(..2) {
        Some("0x" | "0X") => 16,
        Some("0b" | "0B") => 2,
        Some("0o" | "0O") => 8,
        _ => {
            return text
                .bytes()
                .all(|c| c.is_ascii_digit())
                .then(|| text.parse().ok())?;
        }
    };
    i128::from_str_radix(&text[2..], radix).ok()
}
