//! Printed lines, text parsing, command-line arguments, sorting and views.
use super::*;
use crate::records::Shape;

pub(super) enum Item {
    Text(String),
    Scalar(Value),
    Bytes(Buffer),
    Fixed(Value, u64),
}

impl<'a> Lower<'a> {
    pub(super) fn own(&self, op: &str) -> bool {
        self.symbols.contains_key(op)
    }

    pub(super) fn leaves(&self, n: &Node) -> bool {
        leaves(n, &|op: &str| self.own(op))
    }

    /// Whether the words among the local operators keep their usual meaning.
    pub(super) fn plain(&self) -> bool {
        !["neg", "bitnot", "popcnt", "ctz", "clz"]
            .iter()
            .any(|op| self.own(op))
    }

    /// Whether a form denotes a buffer view rather than a value.
    pub(super) fn is_view(&self, n: &Node) -> bool {
        match n.call() {
            Ok(("slice", _)) => true,
            Ok((op @ ("arg" | "key" | "word" | "part"), _)) => !self.own(op),
            Ok((op @ ("if" | "cond" | "do"), _)) if !self.own(op) => {
                choices(n).is_some_and(|v| v.iter().any(|n| self.is_view(n)))
            }
            Ok(_) => false,
            Err(_) => match &n.form {
                Form::Atom(s) => {
                    matches!(self.lookup(s), Some(Local::Buf(_) | Local::List(..)))
                }
                Form::Text(_) => true,
                Form::List(_) => false,
            },
        }
    }

    /// A view that a condition selects. Only one choice can be a buffer, so
    /// that the result still stands for one buffer.
    pub(super) fn chosen(&mut self, n: &'a Node<'a>) -> Result<Buffer> {
        self.modern("texts that a condition selects");
        let (op, args) = n.call()?;
        self.scopes.push(HashMap::default());
        match (op, args) {
            ("do", [keep, _]) => {
                self.declaration(keep, &[], None, &mut 0)?;
            }
            ("if", [test, ..]) => {
                self.typed(test, Ty::Bool)?;
            }
            _ => {
                for clause in args {
                    let test = &clause.list()?[0];
                    if !test.is("else") {
                        self.typed(test, Ty::Bool)?;
                    }
                }
            }
        }
        let mut found: Option<(Buffer, bool)> = None;
        for x in choices(n).unwrap_or_default() {
            if self.leaves(x) {
                self.typed(x, Ty::Unit)?;
                continue;
            }
            if !self.is_view(x) {
                let text = "this choice must be a text or buffer like the other";
                return Err(x.span.err("E_TYPE", text));
            }
            let b = self.buffer(x, false)?;
            let fixed = matches!(x.form, Form::Text(_));
            if let Some((old, plain)) = &found {
                b.ty.expect(old.ty, x.span)?;
                if !fixed && !plain && b.root != old.root {
                    let text = "the choices are different buffers, only one can be";
                    return Err(x.span.err("E_ALIAS", text));
                }
            }
            if found.as_ref().is_none_or(|f| f.1) {
                found = Some((b, fixed));
            }
        }
        self.scopes.pop();
        let (b, _) = found.ok_or_else(|| n.span.err("E_BUFFER", "expected a buffer"))?;
        Ok(Buffer {
            known: None,
            writable: false,
            ..b
        })
    }

    /// Every variant needs a clause if a match has no else.
    pub(super) fn covered(&mut self, x: &'a Node<'a>, cases: &[Node], span: Span) -> Result<()> {
        let ty = self.scalar(x, None)?.ty;
        let all = match self.records.shape(ty) {
            Some(Shape::Enum(tags)) => tags.clone(),
            _ if ty == Ty::Bool => vec!["true".into(), "false".into()],
            _ => return Err(span.err("E_BRANCH", "a match on numbers needs an else clause")),
        };
        let missing = all.iter().filter(|s| !cases.iter().any(|c| c.is(s)));
        let missing: Vec<_> = missing.map(String::as_str).collect();
        if !missing.is_empty() {
            let text = format!("no clause for {}", missing.join(", "));
            return Err(span.err("E_BRANCH", text));
        }
        Ok(())
    }

    /// (sort BUFFER A B LESS) merges into memory of the same size and back.
    pub(super) fn arrange(
        &mut self,
        a: &'a Node<'a>,
        names: [&'a Node<'a>; 2],
        less: &'a Node<'a>,
    ) -> Result<()> {
        self.modern("sorting by a condition");
        let b = self.buffer(a, true)?;
        let active = self.active;
        match b.known {
            Some(n) => {
                let size = self.records.layout(b.ty).1;
                self.storage(Ty::U(8), n * size, false, a.span)?;
            }
            None => self.body.lists.push(None),
        }
        self.scopes.push(HashMap::default());
        for id in names {
            self.bind(id, Local::Scalar(Value::new(b.ty, ""), false))?;
        }
        // This is no loop that break or continue could mean.
        let loops = std::mem::take(&mut self.loops);
        self.typed(less, Ty::Bool)?;
        self.loops = loops;
        self.scopes.pop();
        self.active = active;
        Ok(())
    }

    /// (word TEXT I) or (part TEXT SEPARATOR I)
    pub(super) fn cut(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Buffer> {
        let (source, separator, i) = match (op, args) {
            ("word", [source, i]) => (source, None, i),
            ("part", [source, s, i]) => (source, Some(s), i),
            ("word", _) => return Err(span.err("E_ARITY", "use (word text index)")),
            _ => return Err(span.err("E_ARITY", "use (part text separator index)")),
        };
        let b = self.buffer(source, false)?;
        b.ty.expect(Ty::U(8), source.span)?;
        let separator = match separator {
            Some(s) => self.typed(s, Ty::U(8))?.code,
            None => self.code(crate::ir::SPACES),
        };
        let i = self.typed(i, U64)?.code;
        self.body.cuts = true;
        let (name, len) = (self.id(), self.id());
        self.line(format_args!(
            "uint64_t {len}; const uint8_t *const {name} = l_cut({}, {}, {separator}, {i}, &{len});",
            b.name, b.len
        ));
        Ok(Buffer {
            name,
            len,
            known: None,
            writable: false,
            ..b
        })
    }

    // Evaluate every item first. A trap in any of them then prints nothing,
    // and the pieces of one line cannot interleave with a callee's output.
    pub(super) fn items(&mut self, args: &'a [Node<'a>]) -> Result<Vec<Item>> {
        let mut items = Vec::new();
        for x in args {
            items.push(match (&x.form, x.call()) {
                (Form::Text(s), _) => Item::Text(s.to_string()),
                (_, Ok(("fixed", [value, digits]))) if !self.own("fixed") => {
                    let v = self.scalar(value, None)?;
                    if !v.ty.float() {
                        return Err(value.span.err("E_TYPE", "fixed takes an f32 or f64 value"));
                    }
                    let n = digits.atom().ok().and_then(int_literal);
                    let n = n.filter(|n| (0..=17).contains(n)).ok_or_else(|| {
                        digits
                            .span
                            .err("E_LENGTH", "expected 0 to 17 decimal places")
                    })?;
                    Item::Fixed(v, n as u64)
                }
                _ if self.is_view(x) => {
                    let b = self.buffer(x, false)?;
                    if b.ty != Ty::U(8) {
                        let text = format!("print shows u8 text, not a buffer of {}", b.ty);
                        return Err(x.span.err("E_TYPE", text));
                    }
                    Item::Bytes(b)
                }
                _ => {
                    let v = self.scalar(x, None)?;
                    if matches!(self.records.shape(v.ty), Some(Shape::Enum(_))) {
                        self.modern("names of variants");
                    } else if matches!(v.ty, Ty::Named(_)) {
                        return Err(x
                            .span
                            .err("E_TYPE", "print requires a scalar, enum or text"));
                    }
                    Item::Scalar(v)
                }
            });
        }
        Ok(items)
    }
    pub(super) fn print(&mut self, fd: u8, args: &'a [Node<'a>]) -> Result<()> {
        self.body.effects |= OUTPUT;
        let items = self.items(args)?;
        self.body.float_print |= items.iter().any(|i| match i {
            Item::Scalar(v) => v.ty.float(),
            Item::Fixed(..) => true,
            _ => false,
        });
        self.body.repeat_output |= items.len() > 1 && fd == 1;
        if !self.emit {
            return Ok(());
        }
        // Join neighboring literals and the line feed into one write.
        let mut text = String::new();
        let last = items.len();
        for (i, item) in items.into_iter().enumerate() {
            if let Item::Text(s) = item {
                text.push_str(&s);
                continue;
            }
            self.piece(fd, &std::mem::take(&mut text), false);
            let end = u8::from(i + 1 == last);
            match item {
                Item::Text(_) => {}
                Item::Bytes(b) => {
                    self.line(format_args!(
                        "l_print_s({fd}, {}, {}, {end});",
                        b.name, b.len
                    ));
                }
                Item::Fixed(v, digits) => {
                    self.line(format_args!(
                        "l_print_fixed({fd}, {}, {digits}, {end});",
                        v.code
                    ));
                }
                Item::Scalar(v) => {
                    let name = match v.ty {
                        Ty::U(_) => "u",
                        Ty::I(_) => "i",
                        Ty::Bool => "b",
                        Ty::F(32) => "f32",
                        _ => "f64",
                    };
                    self.line(format_args!("l_print_{name}({fd}, {}, {end});", v.code));
                }
            }
            if end == 1 {
                return Ok(());
            }
        }
        text.push('\n');
        self.piece(fd, &text, true);
        Ok(())
    }

    fn piece(&mut self, fd: u8, text: &str, last: bool) {
        if text.is_empty() {
            return;
        }
        // Fixed width octal escapes work for any byte, including NUL.
        let mut lit = String::new();
        for byte in text.bytes() {
            write!(lit, "\\{byte:03o}").unwrap();
        }
        let op = if last { "l_write" } else { "l_put" };
        self.line(format_args!("{op}({fd}, \"{lit}\", {});", text.len()));
    }

    /// (parse RESULT view) returns a declared result. (parse SCALAR view)
    /// returns the value and traps on anything else.
    pub(super) fn parse(
        &mut self,
        t: &'a Node<'a>,
        view: &'a Node<'a>,
        span: Span,
    ) -> Result<Value> {
        let named = self.records.at(t)?;
        let ty = match self.records.shape(named) {
            Some(Shape::Result(inner)) => *inner,
            _ => named,
        };
        if !ty.numeric() {
            return Err(t
                .span
                .err("E_TYPE", "parse needs a number type or a result of one"));
        }
        let b = self.buffer(view, false)?;
        b.ty.expect(Ty::U(8), view.span)?;
        let (bits, code) = (self.id(), self.id());
        self.line(format_args!("uint64_t {bits};"));
        let call = if ty.float() {
            self.body.float_parse = true;
            format!(
                "l_parse_float({}, {}, {}, &{bits})",
                b.name,
                b.len,
                u8::from(ty == Ty::F(32))
            )
        } else {
            self.body.int_parse = true;
            let signed = u8::from(matches!(ty, Ty::I(_)));
            format!(
                "l_parse_int({}, {}, {}, {signed}, &{bits})",
                b.name,
                b.len,
                ty.bits()
            )
        };
        self.line(format_args!("const int {code} = {call};"));
        let value = match ty {
            Ty::F(n) => format!("l_from_bits{n}({bits})"),
            _ => format!("({}){bits}", ty.c()),
        };
        if named == ty {
            self.guard(format_args!("!{code}"), "R_PARSE", span);
            return Ok(self.eval(ty, value));
        }
        Ok(self.eval(
            named,
            format_args!("({}){{!{code}, {value}, (uint64_t){code}}}", named.c()),
        ))
    }

    /// (arg i) is a read-only view of one command-line argument.
    pub(super) fn argument(&mut self, i: &'a Node<'a>, span: Span) -> Result<Buffer> {
        self.body.effects |= ARGS;
        let at = self.typed(i, U64)?.code;
        self.guard(format_args!("{at} < l_arg_count()"), "R_BOUNDS", i.span);
        let (name, len) = (self.id(), self.id());
        self.line(format_args!(
            "uint64_t {len}; const uint8_t *const {name} = l_arg({at}, &{len});"
        ));
        Ok(Buffer {
            root: Origin::Site(span.start),
            name,
            len,
            known: None,
            ty: Ty::U(8),
            writable: false,
            bit: None,
        })
    }

    pub(super) fn sort(&mut self, a: &'a Node<'a>) -> Result<()> {
        let b = self.buffer(a, true)?;
        if matches!(b.ty, Ty::Named(_)) {
            return Err(a.span.err(
                "E_TYPE",
                "sort orders numbers and bools, use (sort b x y CONDITION) where x goes before y",
            ));
        }
        self.body.sorts = true;
        if let Some(bit) = &b.bit {
            self.line(format_args!("l_sort_bits({}, {bit}, {});", b.name, b.len));
            return Ok(());
        }
        let kind = match b.ty {
            Ty::I(_) => 1,
            Ty::F(_) => 2,
            _ => 0,
        };
        self.line(format_args!(
            "l_sort({}, {}, {}, {kind});",
            b.name,
            b.len,
            b.ty.bits()
        ));
        Ok(())
    }

    /// Leave the current function. Static buffers need no cleanup.
    pub(super) fn leave(&mut self, args: &'a [Node<'a>], span: Span) -> Result<()> {
        if self.window.is_some() {
            return Err(span.err("E_LOOP", "return cannot leave a window action"));
        }
        let f = &self.functions[self.index];
        let ret = if f.script { Ty::Unit } else { f.ret };
        match args {
            [] if ret == Ty::Unit => {
                self.line(if f.script { "return 0;" } else { "return;" });
            }
            [x] if ret != Ty::Unit => {
                let v = self.typed(x, ret)?;
                self.line(format_args!("return {};", v.code));
            }
            _ => {
                let form = if ret == Ty::Unit {
                    "(return)"
                } else {
                    "(return value)"
                };
                return Err(span.err("E_ARITY", format!("use {form} in this function")));
            }
        }
        Ok(())
    }

    /// Clauses run top to bottom. Each may hold several forms, like `do`.
    pub(super) fn cond(
        &mut self,
        clauses: &'a [Node<'a>],
        expected: Option<Ty>,
        span: Span,
    ) -> Result<Value> {
        let usage = "use (cond (test body...) ... (else body...))";
        let end = self.id();
        let at = self.body.code.len();
        let (dst, mut ty) = (self.id(), None);
        let quiet = expected == Some(Ty::Unit);
        for (i, clause) in clauses.iter().enumerate() {
            let [test, body @ ..] = clause.list()? else {
                return Err(clause.span.err("E_ARITY", usage));
            };
            if body.is_empty() {
                return Err(clause.span.err("E_ARITY", usage));
            }
            let complete = test.is("else");
            if complete && i + 1 != clauses.len() {
                return Err(clause.span.err("E_BRANCH", "else must be the last clause"));
            }
            self.line("{");
            if !complete {
                let v = self.typed(test, Ty::Bool)?;
                self.line(format_args!("if ({}) {{", v.code));
            }
            self.scopes.push(HashMap::default());
            let last = body.last().unwrap();
            let v = if quiet && body.len() == 1 && idle(last) {
                Value::unit()
            } else if self.leaves(last) {
                self.sequence(body, Some(Ty::Unit))?
            } else {
                let v = self.sequence(body, ty.or(expected))?;
                v.ty.expect(*ty.get_or_insert(v.ty), last.span)?;
                v
            };
            self.scopes.pop();
            if v.ty != Ty::Unit {
                self.line(format_args!("{dst} = {};", v.code));
            }
            if !complete {
                self.line(format_args!("goto {end};\n}}"));
            }
            self.line("}");
        }
        if clauses.is_empty() {
            return Err(span.err("E_ARITY", usage));
        }
        // Only literals: values that somebody forgot to use.
        let literal = |c: &Node| matches!(c.list(), Ok([_, x]) if idle(x));
        let ty = match ty {
            None if quiet && clauses.iter().all(literal) => U64,
            _ => ty.unwrap_or(Ty::Unit),
        };
        self.line(format_args!("{end}:;"));
        if ty == Ty::Unit {
            return Ok(Value::unit());
        }
        if !closed(clauses) {
            return Err(span.err("E_BRANCH", "value-producing cond needs an else clause"));
        }
        if self.emit {
            let declaration = format!("{} {dst};\n", ty.c());
            self.body.code.insert_str(at, &declaration);
        }
        Ok(Value::new(ty, dst))
    }
}
