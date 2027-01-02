//! Text from values: str, repr, f-strings, formats and print.
use super::*;

const F64: Ty = Ty::F(64);
/// Stands for a part of a format that is only known at run time.
const MARK: char = '\u{1}';

enum Piece {
    Text(Vec<u8>),
    /// An int, a u64 or a str.
    Value(Value),
    /// The elements of a list with separators.
    Each(Value),
}

#[derive(Default)]
pub struct Spec {
    fill: Option<char>,
    align: u8,
    sign: u8,
    mark: bool,
    zero: bool,
    width: Option<Src>,
    comma: Option<&'static str>,
    digits: Option<Src>,
    kind: u8,
}

impl<'a> Plain<'a> {
    fn constant_text(&mut self, v: &[(&str, bool)], pick: Src) -> Value {
        let d = self.fresh(T::Str);
        let end = self.b.label();
        for (s, yes) in v {
            let t = self.literal(s);
            self.hold(&d, &t);
            if !yes {
                self.b.branch(Bin::Eq, Ty::Bool, pick, Src::K(0), true, end);
            }
        }
        self.b.mark(end);
        let p = d.into_iter().map(Src::R).collect();
        Value { t: T::Str, p }
    }
    /// What str(...) yields.
    pub fn text(&mut self, v: &Value, at: Span) -> Result<Value> {
        match v.t {
            T::Str => Ok(v.clone()),
            T::Any => Ok(self.zero(T::Str)),
            T::None => Ok(self.literal("None")),
            T::Int | T::Nat => {
                let t = self.lib("_int_text", std::slice::from_ref(v), at)?;
                Ok(Value::new(T::Str, &t.p))
            }
            T::Wide => {
                let half = self.halves(v);
                self.lib("_wide_text", &half, at)
            }
            T::Float => self.lib("_float_text", std::slice::from_ref(v), at),
            T::Bool => Ok(self.constant_text(&[("False", false), ("True", true)], v.p[0])),
            T::Opt(_) => {
                let inner = self.inside(v);
                self.either_text(v.p[0], &inner, false, at)
            }
            T::Mix(_) => self.cases(v, Some(T::Str), "", at, &mut |p, x| p.text(x, at)),
            _ => self.repr(v, at),
        }
    }
    pub fn either_text(&mut self, tag: Src, v: &Value, quoted: bool, at: Span) -> Result<Value> {
        let d = self.fresh(T::Str);
        let none = self.literal("None");
        self.hold(&d, &none);
        let end = self.b.label();
        self.b.branch(Bin::Eq, Ty::Bool, tag, Src::K(0), true, end);
        let t = if quoted {
            self.repr(v, at)?
        } else {
            self.text(v, at)?
        };
        self.hold(&d, &t);
        self.b.mark(end);
        let p = d.into_iter().map(Src::R).collect();
        Ok(Value { t: T::Str, p })
    }
    pub fn repr(&mut self, v: &Value, at: Span) -> Result<Value> {
        match v.t {
            T::Str | T::Bytes => {
                let quoted = Value::new(T::Str, &v.p);
                self.lib("_quote", &[quoted, calls::flag(v.t == T::Bytes)], at)
            }
            T::List(c) if self.array(c) => {
                let v = self.view(v, at)?;
                let text = Value::new(T::Str, &v.p);
                let text = self.lib("_quote_array", &[text], at)?;
                let (a, b) = (b"bytearray(".to_vec(), b")".to_vec());
                self.glue(vec![Piece::Text(a), Piece::Value(text), Piece::Text(b)], at)
            }
            T::List(c) => {
                let (a, b) = match self.queue(c) {
                    true => ("deque([", "])"),
                    false => ("[", "]"),
                };
                let (a, b) = (self.literal(a), self.literal(b));
                self.lib("_repr_list", &[v.clone(), a, b], at)
            }
            T::Row(_) => {
                let list = self.list_of(v, at)?;
                self.lib("_repr_row", &[list], at)
            }
            T::Set(_) => {
                let list = self.list_of(v, at)?;
                self.lib("_repr_set", &[list], at)
            }
            T::Dict(_, _, 0) => self.lib("_repr_dict", std::slice::from_ref(v), at),
            T::Dict(..) => Err(at.err("E_PLAIN", "print dict(...) of a defaultdict or Counter")),
            T::Opt(_) => {
                let inner = self.inside(v);
                self.either_text(v.p[0], &inner, true, at)
            }
            T::Tuple(_) | T::Fixed(_) => {
                let list = matches!(v.t, T::Fixed(_));
                let v = &self.peek(v);
                let types = self.elements(v.t);
                let start: &[u8] = if list { b"[" } else { b"(" };
                let (mut pieces, mut i) = (vec![Piece::Text(start.to_vec())], 0);
                for (k, t) in types.iter().enumerate() {
                    if k > 0 {
                        pieces.push(Piece::Text(b", ".to_vec()));
                    }
                    let n = self.parts(*t).len();
                    let x = self.repr(&Value::new(*t, &cut(v, i, n)), at)?;
                    i += n;
                    pieces.push(Piece::Value(x));
                }
                let end: &[u8] = match types.len() {
                    _ if list => b"]",
                    1 => b",)",
                    _ => b")",
                };
                pieces.push(Piece::Text(end.to_vec()));
                self.glue(pieces, at)
            }
            T::Mix(_) => self.cases(v, Some(T::Str), "", at, &mut |p, x| p.repr(x, at)),
            T::Found(_) => Err(at.err("E_PLAIN", "print a group of the match")),
            _ => self.text(v, at),
        }
    }
    /// One text from several pieces.
    fn glue(&mut self, pieces: Vec<Piece>, at: Span) -> Result<Value> {
        let mut all = Vec::new();
        for p in pieces {
            all.push(match p {
                Piece::Text(s) if s.is_empty() => continue,
                Piece::Text(s) => {
                    let t = self.b.text(&s);
                    Value::new(T::Str, &[t.base, t.len])
                }
                Piece::Value(v) | Piece::Each(v) => self.text(&v, at)?,
            });
        }
        if all.is_empty() {
            return Ok(self.literal(""));
        }
        if all.len() == 1 {
            return Ok(all.remove(0));
        }
        let mut n = Src::K(0);
        for v in &all {
            n = self.b.bin(Bin::Add, U64, n, v.p[1]);
        }
        let p = self.alloc(n);
        let mut to = p;
        for v in &all {
            self.b.host(Host::Copy, &[v.p[0], v.p[1], to], []);
            to = self.b.bin(Bin::Add, U64, to, v.p[1]);
        }
        Ok(Value::new(T::Str, &[p, n]))
    }
    /// A value as a piece. Objects become text now, as they can change later.
    fn piece(&mut self, v: &Value, at: Span) -> Result<Piece> {
        Ok(Piece::Value(match v.t {
            T::Int | T::Nat | T::Str => v.clone(),
            _ => self.text(v, at)?,
        }))
    }
    fn pieces(&mut self, parts: &'a [Node<'a>], out: &mut Vec<Piece>) -> Result<()> {
        for (i, x) in parts.iter().enumerate() {
            if let Form::Text(s) = &x.form {
                out.push(Piece::Text(s.as_bytes().to_vec()));
                continue;
            }
            let (_, [value, kind, spec, lead]) = x.call()? else {
                unreachable!()
            };
            if let Form::Text(s) = &lead.form {
                out.push(Piece::Text(s.as_bytes().to_vec()));
            }
            let v = self.expr(value)?;
            let v = parts[i + 1..]
                .iter()
                .fold(v, |v, later| self.keep_over(&v, later));
            let v = match kind.atom()? {
                "r" => self.repr(&v, x.span)?,
                "s" => self.text(&v, x.span)?,
                _ => v,
            };
            let (mut text, mut dynamic) = (String::new(), Vec::new());
            for s in spec.call()?.1 {
                match &s.form {
                    Form::Text(s) => text.push_str(s),
                    _ => {
                        text.push(MARK);
                        dynamic.push(self.whole(&s.call()?.1[0])?.p[0]);
                    }
                }
            }
            out.push(if text.is_empty() {
                self.piece(&v, x.span)?
            } else {
                let spec = self.spec_of(&text, &dynamic, x)?;
                Piece::Value(self.format(&v, &spec, x.span)?)
            });
        }
        Ok(())
    }
    pub fn fstring(&mut self, parts: &'a [Node<'a>], at: Span) -> Result<Value> {
        let mut out = Vec::new();
        self.pieces(parts, &mut out)?;
        self.glue(out, at)
    }

    /// Read `[[fill]align][sign][#][0][width][,][.digits][kind]`.
    pub fn spec_of(&mut self, text: &str, dynamic: &[Src], n: &Node) -> Result<Spec> {
        let c: Vec<char> = text.chars().collect();
        let mut dynamic = dynamic.iter();
        let (mut s, mut i) = (Spec::default(), 0);
        let align = |c: Option<&char>| c.filter(|c| "<>^=".contains(**c)).map(|c| *c as u8);
        if let Some(a) = align(c.get(1)) {
            (s.fill, s.align, i) = (Some(c[0]), a, 2);
        } else if let Some(a) = align(c.first()) {
            (s.align, i) = (a, 1);
        }
        if let Some(c) = c.get(i).filter(|c| "+- ".contains(**c)) {
            s.sign = *c as u8;
            i += 1;
        }
        if c.get(i) == Some(&'#') {
            s.mark = true;
            i += 1;
        }
        if c.get(i) == Some(&'0') {
            s.zero = true;
            i += 1;
        }
        let mut number = |i: &mut usize| {
            if c.get(*i) == Some(&MARK) {
                *i += 1;
                return dynamic.next().copied();
            }
            let n = c[*i..].iter().take_while(|c| c.is_ascii_digit()).count();
            let text: String = c[*i..*i + n].iter().collect();
            *i += n;
            (n > 0).then(|| Src::K(text.parse::<u32>().unwrap_or(u32::MAX).into()))
        };
        s.width = number(&mut i);
        if let Some(c) = c.get(i).filter(|c| ",_".contains(**c)) {
            s.comma = Some(if *c == ',' { "," } else { "_" });
            i += 1;
        }
        if c.get(i) == Some(&'.') {
            i += 1;
            s.digits = number(&mut i);
        }
        if let Some(c) = c.get(i) {
            s.kind = u8::try_from(*c).unwrap_or(0);
            i += 1;
        }
        if i < c.len()
            || s.fill.is_some_and(|c| !c.is_ascii())
            || !b"\0dsfFxXbocn%".contains(&s.kind)
        {
            return self.plain(n, "this format is not supported");
        }
        Ok(s)
    }
    /// Digits behind the point, from a literal or a value.
    pub fn digits(&mut self, n: &'a Node<'a>) -> Result<Src> {
        Ok(self.whole(n)?.p[0])
    }
    /// A float with a fixed number of digits.
    pub fn decimals(&mut self, v: &Value, digits: Src, at: Span) -> Result<Value> {
        if matches!(digits, Src::K(k) if k > 18) {
            return Err(at.err("E_PLAIN", "a float has at most 18 digits here"));
        }
        self.limit(Bin::Le, U64, digits, Src::K(18), "R_VALUE", at);
        let p = self.alloc(Src::K(352));
        let [n] = self.b.host(Host::ShowFixed, &[p, v.p[0], digits], [U64]);
        Ok(Value::new(T::Str, &[p, n]))
    }
    pub fn format(&mut self, v: &Value, s: &Spec, at: Span) -> Result<Value> {
        let v = self.unwrap(v, at);
        if let T::Mix(_) = v.t {
            return self.cases(&v, Some(T::Str), "R_VALUE", at, &mut |p, x| {
                p.format(x, s, at)
            });
        }
        let v = match v.t {
            T::Bool => Value::new(T::Int, &v.p),
            T::Any => return Ok(self.zero(T::Str)),
            T::Int | T::Nat | T::Wide if matches!(s.kind, b'f' | b'F' | b'%') => {
                self.coerce(&v, T::Float, at)
            }
            T::Wide if !matches!(s.kind, 0 | b'd' | b'n') => self.coerce(&v, T::Int, at),
            _ => v,
        };
        let signed = Src::K(0);
        let (text, minus) = match v.t {
            T::Wide => (self.text(&v, at)?, Some((I64, v.p[1]))),
            T::Int | T::Nat => {
                let ty = if v.t == T::Nat { U64 } else { I64 };
                let t = match s.kind {
                    0 | b'd' | b'n' => self.text(&v, at)?,
                    b'c' => self.lib("_chr", std::slice::from_ref(&v), at)?,
                    b'x' | b'X' | b'b' | b'o' => {
                        let (base, mark) = match s.kind {
                            b'b' => (2, "0b"),
                            b'o' => (8, "0o"),
                            b'x' => (16, "0x"),
                            _ => (16, "0X"),
                        };
                        let base = Self::int(base);
                        let t = self.lib(
                            "_base_text",
                            &[v.clone(), base, calls::flag(s.kind == b'X')],
                            at,
                        )?;
                        if s.mark && !s.zero {
                            let mark = self.literal(mark);
                            self.lib("_mark", &[t, mark], at)?
                        } else if s.mark {
                            // Zeros go between the mark and the digits.
                            let w = s.width.unwrap_or(signed);
                            let w = self.b.bin(Bin::Sub, I64, w, Src::K(2));
                            let w = Value::new(T::Int, &[w]);
                            let t = self.pad(&t, w, "0", b'=', at)?;
                            let mark = self.literal(mark);
                            self.lib("_mark", &[t, mark], at)?
                        } else {
                            t
                        }
                    }
                    _ => return Err(at.err("E_TYPE", "this format does not work for int")),
                };
                (t, Some((ty, v.p[0])))
            }
            T::Float => {
                let t = match s.kind {
                    b'f' | b'F' => self.decimals(&v, s.digits.unwrap_or(Src::K(6)), at)?,
                    b'%' => {
                        let x = self.b.bin(Bin::Mul, F64, v.p[0], Src::K(100f64.to_bits()));
                        let x = Value::new(T::Float, &[x]);
                        let t = self.decimals(&x, s.digits.unwrap_or(Src::K(6)), at)?;
                        self.glue(vec![Piece::Value(t), Piece::Text(b"%".to_vec())], at)?
                    }
                    0 if s.digits.is_none() => self.text(&v, at)?,
                    0 => return Err(at.err("E_PLAIN", "write the kind of the format, as in :.2f")),
                    _ => return Err(at.err("E_TYPE", "this format does not work for float")),
                };
                (t, Some((F64, v.p[0])))
            }
            T::Str if matches!(s.kind, 0 | b's') => {
                let mut t = v.clone();
                if let Some(d) = s.digits {
                    t.p[1] = self.b.bin(Bin::Min, U64, t.p[1], d);
                }
                (t, None)
            }
            t => {
                let text = format!("this format does not work for {}", self.show(t));
                return Err(at.err("E_TYPE", text));
            }
        };
        let mut text = text;
        if let Some(c) = s.comma {
            if matches!(s.kind, b'x' | b'X' | b'b' | b'o') {
                return Err(at.err("E_PLAIN", "this format is not supported"));
            }
            let c = self.literal(c);
            text = self.lib("_commas", &[text, c], at)?;
        }
        if let (b'+' | b' ', Some((ty, x))) = (s.sign, minus) {
            let plus = if s.sign == b'+' { "+" } else { " " };
            let plus = self.literal(plus);
            let d = self.fresh(T::Str);
            self.hold(&d, &text);
            let end = self.b.label();
            self.b.branch(Bin::Lt, ty, x, Src::K(0), true, end);
            let more = self.glue(vec![Piece::Value(plus), Piece::Value(text)], at)?;
            self.hold(&d, &more);
            self.b.mark(end);
            text = Value {
                t: T::Str,
                p: d.into_iter().map(Src::R).collect(),
            };
        }
        let Some(w) = s.width else { return Ok(text) };
        let number = minus.is_some();
        let align = match s.align {
            0 if s.zero && number => b'=',
            0 if number => b'>',
            0 => b'<',
            a => a,
        };
        if align == b'=' && s.comma.is_some() {
            return Err(at.err("E_PLAIN", "zeros together with commas are not supported"));
        }
        let fill = s.fill.unwrap_or(if s.zero { '0' } else { ' ' });
        self.pad(
            &text,
            Value::new(T::Int, &[w]),
            &fill.to_string(),
            align,
            at,
        )
    }
    fn pad(&mut self, t: &Value, w: Value, fill: &str, align: u8, at: Span) -> Result<Value> {
        let fill = self.literal(fill);
        self.lib("_pad", &[t.clone(), w, fill, Self::int(align.into())], at)
    }

    /// The old `text % values`.
    pub fn percent(
        &mut self,
        s: &str,
        raw: bool,
        b: &'a Node<'a>,
        n: &'a Node<'a>,
    ) -> Result<Value> {
        let at = n.span;
        let mut values = Vec::new();
        if let Ok(("tuple", items)) = b.call() {
            for x in items {
                values.push(self.expr(x)?);
            }
        } else {
            let v = self.expr(b)?;
            let mut i = 0;
            for t in self.elements(v.t) {
                let n = self.parts(t).len();
                values.push(Value::new(t, &cut(&v, i, n)));
                i += n;
            }
            if !matches!(v.t, T::Tuple(_)) {
                values.push(v);
            }
        }
        let mut values = values.into_iter();
        let mut next = || {
            values
                .next()
                .ok_or_else(|| at.err("E_ARGS", "too few values for this text"))
        };
        let (mut out, mut text) = (Vec::new(), String::new());
        let mut rest = s;
        while let Some(i) = rest.find('%') {
            text.push_str(&rest[..i]);
            rest = &rest[i + 1..];
            if let Some(r) = rest.strip_prefix('%') {
                text.push('%');
                rest = r;
                continue;
            }
            let end = rest.find(|c: char| c.is_ascii_alphabetic());
            let Some(end) = end else {
                return self.plain(n, "this format is not supported");
            };
            let (flags, kind) = (&rest[..end], &rest[end..=end]);
            rest = &rest[end + 1..];
            let kind = if matches!(kind, "i" | "u") { "d" } else { kind };
            let (left, flags) = (flags.contains('-'), flags.replace('-', ""));
            let mut dynamic = Vec::new();
            for _ in 0..flags.matches('*').count() {
                let v = next()?;
                dynamic.push(self.as_int(&v, at)?.p[0]);
            }
            let flags = flags.replace('*', &MARK.to_string());
            let mut v = next()?;
            if kind == "d" {
                v = self.unwrap(&v, at);
            }
            match kind {
                "s" | "b" if raw => {
                    let view = self.view(&v, at)?;
                    v = Value::new(T::Str, &view.p);
                }
                "s" => v = self.text(&v, at)?,
                "r" => v = self.repr(&v, at)?,
                "d" if self.mask(v.t) & mix::FLOAT != 0 => {
                    v = self.solo(&v, mix::NUMBER, "R_TYPE", at);
                    v = self.convert("int", &v, n)?;
                }
                _ => {}
            }
            let align = if left { "<" } else { ">" };
            let align = if flags.starts_with('0') && !left {
                ""
            } else {
                align
            };
            let kind = if matches!(kind, "r" | "s" | "b") {
                "s"
            } else {
                kind
            };
            let spec = self.spec_of(&format!("{align}{flags}{kind}"), &dynamic, n)?;
            out.push(Piece::Text(std::mem::take(&mut text).into_bytes()));
            out.push(Piece::Value(self.format(&v, &spec, at)?));
        }
        text.push_str(rest);
        out.push(Piece::Text(text.into_bytes()));
        if values.next().is_some() {
            return Err(at.err("E_ARGS", "too many values for this text"));
        }
        self.glue(out, at)
    }
    /// `"{} {name:>5}".format(...)` with a literal text.
    pub fn format_call(&mut self, s: &str, args: &'a [Node<'a>], n: &'a Node<'a>) -> Result<Value> {
        let at = n.span;
        let (mut all, mut named) = (Vec::new(), Vec::new());
        for x in args {
            match x.call() {
                Ok(("named", [name, v])) => named.push((name.atom()?, self.expr(v)?)),
                _ => all.push(self.expr(x)?),
            }
        }
        let mut auto = 0;
        let mut value = |name: &str| {
            let v = if name.is_empty() {
                auto += 1;
                all.get(auto - 1)
            } else if let Ok(i) = name.parse::<usize>() {
                all.get(i)
            } else {
                named.iter().find(|v| v.0 == name).map(|v| &v.1)
            };
            v.cloned()
                .ok_or_else(|| at.err("E_ARGS", format!("no value for {{{name}}}")))
        };
        let (mut out, mut text) = (Vec::new(), String::new());
        let mut rest = s;
        while let Some(c) = rest.chars().next() {
            if rest.starts_with("{{") || rest.starts_with("}}") {
                text.push(c);
                rest = &rest[2..];
                continue;
            }
            if c != '{' {
                text.push(c);
                rest = &rest[c.len_utf8()..];
                continue;
            }
            let (mut depth, mut end) = (0, 0);
            for (i, c) in rest.char_indices() {
                depth += i32::from(c == '{') - i32::from(c == '}');
                end = i;
                if depth == 0 {
                    break;
                }
            }
            if depth != 0 {
                return Err(at.err("E_STRING", "expected '}' in the format"));
            }
            let inner = &rest[1..end];
            rest = &rest[end + 1..];
            let (name, spec) = inner.split_once(':').unwrap_or((inner, ""));
            let (name, kind) = name.split_once('!').unwrap_or((name, ""));
            let mut v = value(name)?;
            match kind {
                "r" => v = self.repr(&v, at)?,
                "s" => v = self.text(&v, at)?,
                _ => {}
            }
            let (mut spec, mut dynamic) = (spec.to_string(), Vec::new());
            while let Some(i) = spec.find('{') {
                let Some(k) = spec[i..].find('}') else { break };
                let w = value(&spec[i + 1..i + k])?;
                dynamic.push(self.as_int(&w, at)?.p[0]);
                spec.replace_range(i..=i + k, &MARK.to_string());
            }
            out.push(Piece::Text(std::mem::take(&mut text).into_bytes()));
            out.push(if spec.is_empty() {
                self.piece(&v, at)?
            } else {
                let spec = self.spec_of(&spec, &dynamic, n)?;
                Piece::Value(self.format(&v, &spec, at)?)
            });
        }
        out.push(Piece::Text(text.into_bytes()));
        self.glue(out, at)
    }

    // Print.
    fn put(&mut self, fd: Src, v: &Value, last: bool, at: Span) -> Result<()> {
        let last = Src::K(last.into());
        match v.t {
            T::Any => {}
            T::Int => {
                self.b.host(Host::PutI, &[fd, v.p[0], last], []);
            }
            T::Nat => {
                self.b.host(Host::PutU, &[fd, v.p[0], last], []);
            }
            _ => {
                let t = self.text(v, at)?;
                self.b.host(Host::PutS, &[fd, t.p[0], t.p[1], last], []);
            }
        }
        Ok(())
    }
    pub fn print_values(&mut self, fd: u64, all: &[Value], at: Span) -> Result<()> {
        for (i, v) in all.iter().enumerate() {
            self.put(Src::K(fd), v, i + 1 == all.len(), at)?;
        }
        Ok(())
    }
    pub fn print(
        &mut self,
        all: &[&'a Node<'a>],
        named: &[(&'a str, &'a Node<'a>)],
        n: &'a Node<'a>,
    ) -> Result<()> {
        let at = n.span;
        let mut fd = 1;
        let mut ends = [Piece::Text(b" ".to_vec()), Piece::Text(b"\n".to_vec())];
        // Every value is there before the first byte is written.
        let mut items = Vec::new();
        for (i, x) in all.iter().enumerate() {
            let mut one = Vec::new();
            match x.call() {
                Ok(("fstring", parts)) => self.pieces(parts, &mut one)?,
                Ok(("*", [list])) => {
                    let v = self.collect(list)?;
                    one.push(Piece::Each(v));
                }
                _ => match &x.form {
                    Form::Text(s) => one.push(Piece::Text(s.as_bytes().to_vec())),
                    _ => {
                        let v = self.expr(x)?;
                        let v = all[i + 1..]
                            .iter()
                            .fold(v, |v, later| self.keep_over(&v, later));
                        one.push(Piece::Value(v));
                    }
                },
            }
            items.push(one);
        }
        // An argument can still change an object that came before it.
        for p in items.iter_mut().flatten() {
            if let Piece::Value(v) = p {
                *p = self.piece(&v.clone(), at)?;
            }
        }
        for (name, x) in named {
            match *name {
                "sep" | "end" => {
                    let slot = usize::from(*name == "end");
                    if x.is("None") {
                        continue;
                    }
                    ends[slot] = match &x.form {
                        Form::Text(s) => Piece::Text(s.as_bytes().to_vec()),
                        _ => {
                            let v = self.expr(x)?;
                            self.piece(&v, x.span)?
                        }
                    };
                }
                "file" => {
                    fd = match self.path(x).as_deref() {
                        Some("sys.stdout") => 1,
                        Some("sys.stderr") => 2,
                        _ => return self.plain(x, "print writes to sys.stdout or sys.stderr"),
                    };
                }
                _ => {
                    self.expr(x)?;
                }
            }
        }
        let [sep, end] = ends;
        let fd = Src::K(fd);
        let stars = items.iter().flatten().any(|p| matches!(p, Piece::Each(_)));
        let first = (stars && items.len() > 1).then(|| {
            let r = self.b.reg(Ty::Bool);
            self.b.set(r, Src::K(1));
            r
        });
        // Constant text collects until a value or the end comes.
        let mut text = Vec::new();
        let join = |p: &mut Self, text: &mut Vec<u8>, v: &Piece| -> Result<()> {
            match v {
                Piece::Text(s) => text.extend(s),
                Piece::Value(v) | Piece::Each(v) => {
                    p.flush(fd, text);
                    p.put(fd, v, false, at)?;
                }
            }
            Ok(())
        };
        let count = items.len();
        for (i, one) in items.iter().enumerate() {
            if let [Piece::Each(list)] = &one[..] {
                self.flush(fd, &mut text);
                let first = first.unwrap_or_else(|| {
                    let r = self.b.reg(Ty::Bool);
                    self.b.set(r, Src::K(1));
                    r
                });
                let mut it = self.over(list, at)?;
                let (head, stop) = (self.b.label(), self.b.label());
                self.b.mark(head);
                let v = self.step(&mut it, stop, at)?;
                self.between(first, fd, &sep, at)?;
                self.put(fd, &v, false, at)?;
                self.b.jump(head);
                self.b.mark(stop);
                continue;
            }
            match first {
                Some(first) => {
                    self.flush(fd, &mut text);
                    self.between(first, fd, &sep, at)?;
                }
                None if i > 0 => join(self, &mut text, &sep)?,
                None => {}
            }
            let pieces = one.len();
            for (k, p) in one.iter().enumerate() {
                let last = i + 1 == count && k + 1 == pieces;
                if let (Piece::Value(v), Piece::Text(s), true) = (p, &end, last)
                    && s == b"\n"
                {
                    self.flush(fd, &mut text);
                    if v.t != T::Any {
                        return self.put(fd, v, true, at);
                    }
                }
                join(self, &mut text, p)?;
            }
        }
        join(self, &mut text, &end)?;
        self.flush(fd, &mut text);
        Ok(())
    }
    /// The separator in front of every value but the first.
    fn between(&mut self, first: Reg, fd: Src, sep: &Piece, at: Span) -> Result<()> {
        let (none, done) = (self.b.label(), self.b.label());
        self.b
            .branch(Bin::Ne, Ty::Bool, Src::R(first), Src::K(0), true, none);
        match sep {
            Piece::Text(s) => self.flush(fd, &mut s.clone()),
            Piece::Value(v) | Piece::Each(v) => self.put(fd, v, false, at)?,
        }
        self.b.jump(done);
        self.b.mark(none);
        self.b.set(first, Src::K(0));
        self.b.mark(done);
        Ok(())
    }
    fn flush(&mut self, fd: Src, text: &mut Vec<u8>) {
        if !text.is_empty() {
            let t = self.b.text(text);
            self.b.host(Host::Write, &[fd, t.base, t.len], []);
            text.clear();
        }
    }
}
