//! Lower input iterators and sums directly into the enclosing function.
//! A stream owns exactly one bounded scratch buffer until its loop ends.
use super::*;

impl<'a> Lower<'a> {
    pub(super) fn open_range(&mut self, id: &'a Node<'a>, lo: Value, hi: &Value) -> Result<String> {
        let i = self.id();
        self.line(format_args!(
            "for(uint64_t {i}={}; {i}<{}; ++{i}) {{",
            lo.code, hi.code
        ));
        self.scopes.push(HashMap::default());
        self.bind(id, Local::Scalar(Value::new(U64, &i), false))?;
        Ok(i)
    }

    // User-defined functions keep their meaning in existing range bounds.
    pub(super) fn stream(&self, n: &Node) -> bool {
        matches!(&n.form, Form::List(v) if matches!(v.first().map(|n| &n.form),
             Some(Form::Atom(name @ ("ints" | "chunks" | "lines" | "words"))) if !self.symbols.contains_key(name)))
    }

    pub(super) fn open_digits(&mut self, p: &str, len: &str, ty: Option<Ty>, span: Span) -> Local {
        self.body.effects |= INPUT;
        self.body.decimal_input = true;
        let scanner = self.id();
        let item = self.id();
        let status = self.id();
        self.line(format_args!(
            "l_digits {scanner} = {{ .buf = {p}, .cap = {len} }};"
        ));
        self.line("for (;;) {");
        let (bits, signed) = ty.map_or((0, 0), |t| (t.bits(), u8::from(matches!(t, Ty::I(_)))));
        self.line(format_args!(
            "uint64_t {item}; int {status} = l_scan(&{scanner}, &{item}, {bits}, {signed});"
        ));
        self.guard(format_args!("{status} >= 0"), "R_DECIMAL", span);
        self.line(format_args!("if (!{status}) break;"));
        let value = match ty {
            Some(t) if t != U64 => self.eval(t, format_args!("({}){item}", t.c())),
            _ => Value::new(U64, item),
        };
        Local::Scalar(value, false)
    }

    /// The type named by (ints T) or (ints T capacity).
    pub(super) fn digit_type(&self, source: &Node) -> Result<Option<Ty>> {
        let Ok(("ints", [first, ..])) = source.call() else {
            return Ok(None);
        };
        if first.atom().is_ok_and(is_literal) {
            return Ok(None);
        }
        let ty = Ty::scalar(first)?;
        if !ty.integer() {
            return Err(first.span.err(
                "E_TYPE",
                "ints reads integers, use words and parse for others",
            ));
        }
        Ok(Some(ty))
    }

    /// The longest item of (lines) and (words), and the bytes to reserve.
    pub(super) fn stream_capacity(&self, source: &'a Node<'a>) -> Result<(u64, u64)> {
        let span = source.span;
        if !matches!(self.input, Input::Free) {
            return Err(span.err("E_EFFECT", "cannot nest stdin scanners"));
        }
        let (op, args) = source.call()?;
        let typed = usize::from(self.digit_type(source)?.is_some());
        let n = match &args[typed..] {
            [] if matches!(op, "ints" | "chunks") => 65536,
            [] => crate::ir::LONGEST,
            [size] => int_literal(size.atom()?)
                .filter(|n| (1..=0x7fff_ffff).contains(n))
                .ok_or_else(|| {
                    size.span
                        .err("E_LENGTH", "expected a positive stream capacity")
                })? as u64,
            _ => return Err(span.err("E_ARITY", "expected an optional stream capacity")),
        };
        Ok((n, crate::ir::room(op, n)))
    }

    pub(super) fn open_stream(&mut self, source: &'a Node<'a>) -> Result<Local> {
        let span = source.span;
        let (limit, n) = self.stream_capacity(source)?;
        let op = source.call()?.0;
        let p = self.storage(Ty::U(8), n, false, span)?;
        self.body.activation += crate::ir::STATE;
        self.input = Input::Stream;
        if op == "ints" {
            let ty = self.digit_type(source)?;
            return Ok(self.open_digits(&p, &self.code(format_args!("{n}ULL")), ty, span));
        }
        self.body.effects |= INPUT;
        if op != "chunks" {
            self.body.items = true;
            let (state, status) = (self.id(), self.id());
            let kind = if op == "lines" { "line" } else { "word" };
            self.line(format_args!(
                "l_items {state} = {{ .buf = {p}, .cap = {n}ULL, .limit = {limit}ULL }};"
            ));
            self.line("for (;;) {");
            self.line(format_args!(
                "const int {status} = l_next_{kind}(&{state});"
            ));
            let code = if op == "lines" { "R_LINE" } else { "R_WORD" };
            self.guard(format_args!("{status} != 2"), code, span);
            self.line(format_args!("if (!{status}) break;"));
            let (name, len) = (self.id(), self.id());
            self.line(format_args!(
                "const uint8_t *const {name} = {state}.item; const uint64_t {len} = {state}.size;"
            ));
            return Ok(Local::Buf(Rc::new(Buffer {
                root: Origin::Site(span.start),
                name,
                len,
                known: None,
                ty: Ty::U(8),
                writable: false,
                bit: None,
            })));
        }
        self.line("for (;;) {");
        let used = self.eval(U64, format_args!("l_read({p}, {n}ULL)")).code;
        self.line(format_args!("if (!{used}) break;"));
        Ok(Local::Buf(Rc::new(Buffer {
            root: Origin::Site(span.start),
            name: p,
            len: used,
            known: None,
            ty: Ty::U(8),
            writable: false,
            bit: None,
        })))
    }

    pub(super) fn sum(&mut self, args: &'a [Node<'a>], span: Span) -> Result<Value> {
        if let [a] = args
            && !self.stream(a)
        {
            let b = self.buffer(a, false)?;
            if matches!(b.ty, Ty::Named(_)) {
                return Err(a.span.err("E_TYPE", "sum adds numbers"));
            }
            return Ok(self.sum_buffer(&b));
        }
        let saved = self.active;
        // The first item decides whether to add integers or floats.
        let (at, total) = (self.body.code.len(), self.id());
        let mut stream = false;
        let input = match args {
            [source] | [_, source, _] if self.stream(source) => {
                stream = true;
                let item = self.open_stream(source)?;
                self.scopes.push(HashMap::default());
                if let [id, _, _] = args {
                    self.bind(id, item)?;
                    None
                } else {
                    Some(item)
                }
            }
            [id, source, _] => {
                let b = self.buffer(source, false)?;
                self.each(id, &b)?;
                None
            }
            [id, start, end, expr] => {
                let mut lo = self.typed(start, U64)?;
                let hi = self.typed(end, U64)?;
                if let Some(target) = self.batch_target(id, expr) {
                    self.body.batches.push(target);
                    if self.emit {
                        lo = self.batch_prefix(target, &total, lo, &hi);
                    }
                }
                self.open_range(id, lo, &hi)?;
                None
            }
            _ => {
                return Err(span.err(
                    "E_ARITY",
                    "use (sum source), (sum x source expr) or (sum i start end expr)",
                ));
            }
        };
        self.loops += 1;
        let last = args.last().unwrap();
        let value = match input {
            Some(Local::Scalar(v, _)) => v,
            Some(Local::Buf(b)) => self.sum_buffer(&b),
            _ => self.scalar(last, None)?,
        };
        if !value.ty.numeric() {
            return Err(last
                .span
                .err("E_TYPE", "sum adds numbers, use count for a condition"));
        }
        let ty = if value.ty.float() { Ty::F(64) } else { U64 };
        self.line(format_args!("{total} += ({}){};\n}}", ty.c(), value.code));
        self.loops -= 1;
        self.scopes.pop();
        if stream {
            self.input = Input::Free;
        }
        self.active = saved;
        if self.emit {
            let declaration = format!("{} {total} = 0;\n", ty.c());
            self.body.code.insert_str(at, &declaration);
        }
        if matches!(value.ty, Ty::I(_)) {
            return Ok(self.eval(Ty::I(64), format_args!("(int64_t){total}")));
        }
        Ok(Value::new(ty, total))
    }

    pub(super) fn sum_buffer(&mut self, b: &Buffer) -> Value {
        let (p, n) = (&b.name, &b.len);
        if let Some(bit) = &b.bit {
            return self.eval(U64, format_args!("l_count_bits({p}, {bit}, {n})"));
        }
        if b.ty == Ty::U(8) {
            self.body.byte_sums += 1;
            return self.eval(U64, format_args!("l_sum_u8({p}, {n})"));
        }
        // Signed addition wraps via unsigned arithmetic, as in binary().
        // Floating-point inputs retain left-to-right evaluation in f64.
        let j = self.id();
        let ty = if b.ty.float() { Ty::F(64) } else { U64 };
        let total = self.eval(ty, "0");
        self.line(format_args!(
            "for (uint64_t {j}=0; {j}<{n}; ++{j}) {} += ({}){p}[{j}];",
            total.code,
            ty.c()
        ));
        if matches!(b.ty, Ty::I(_)) {
            self.eval(Ty::I(64), format_args!("(int64_t){}", total.code))
        } else {
            total
        }
    }
}
