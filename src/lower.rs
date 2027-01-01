//! Type check and lower forms to sequenced C statements. Only generated names
//! are used as C identifiers. Each effectful expression executes exactly once.
use crate::memory::HashMap;
use crate::storage::{Layout, Lifetimes};
use crate::syntax::{Form, Node, Result, Span};
use crate::types::*;
use std::fmt::Write as _;
use std::rc::Rc;

mod batch;
mod crypto;
mod data;
mod desktop;
mod dict;
mod list;
mod opt;
mod records;
mod services;
mod streams;
mod text;
mod ui;
pub use batch::emit_batch;

#[derive(Clone)]
struct Value {
    ty: Ty,
    code: String,
    // A 64-bit clz/ctz result is a legal shift exactly when this snapshot
    // is nonzero. The backend can check it independently of the bit count.
    zero_count_source: Option<Box<str>>,
}
impl Value {
    fn new(ty: Ty, code: impl Into<String>) -> Self {
        Self {
            ty,
            code: code.into(),
            zero_count_source: None,
        }
    }
    fn unit() -> Self {
        Self::new(Ty::Unit, "")
    }
}

// Buffer identity must survive slicing and validation without C generation.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Origin {
    Parameter(usize),
    Site(u32),
}

#[derive(Clone)]
struct Buffer {
    root: Origin,
    name: String,
    len: String,
    known: Option<u64>,
    ty: Ty,
    writable: bool,
    // Packed bool slices keep the original byte pointer and an absolute bit offset.
    bit: Option<String>,
}

#[derive(Clone)]
enum Local {
    Scalar(Value, bool),
    Buf(Rc<Buffer>),
    List(Origin, Ty),
    Dict(Origin, String),
}

enum Input {
    Free,
    Stream,
    Borrowed(Origin),
}

#[derive(Default, Clone)]
pub struct Body {
    pub code: String,
    pub features: u32,
    pub effects: u16,
    pub buffers: u64,
    /// Bytes for one activation if the function can call itself.
    pub activation: u64,
    /// The most bytes in each list, if it has a limit, and growing dicts.
    pub lists: Vec<Option<u64>>,
    pub tables: u64,
    /// What keeps this function from the C route, if anything.
    pub modern: Option<&'static str>,
    pub peak: Layout,
    pub calls: Vec<Call>,
    /// Instances of generic functions that do not exist yet.
    pub wants: Vec<(usize, Binds)>,
    pub float_print: bool,
    pub byte_counts: usize,
    pub byte_finds: usize,
    pub byte_sums: usize,
    pub batches: Vec<usize>,
    pub decimal_input: bool,
    pub float_parse: bool,
    pub int_parse: bool,
    pub items: bool,
    pub sorts: bool,
    pub dicts: bool,
    pub cuts: bool,
    pub crypto: bool,
    pub aes: bool,
    pub hex: bool,
    pub packed_bits: u64,
    pub narrowed: u64,
    pub fused: usize,
    pub checks_removed: usize,
    pub copies_removed: usize,
    pub zero_elided: u64,
    pub repeat_output: bool,
}

#[derive(Clone)]
pub struct Call {
    pub target: usize,
    pub span: Span,
    pub stdin_borrowed: bool,
    pub in_window: bool,
    pub repeated: bool,
    pub worker: bool,
}

/// Where each instance of a generic function is.
pub type Instances = HashMap<(usize, Binds), usize>;

struct Lower<'a> {
    records: &'a crate::records::Records,
    functions: &'a [Function<'a>],
    symbols: &'a HashMap<&'a str, usize>,
    instances: Option<&'a Instances>,
    scopes: Vec<HashMap<&'a str, Local>>,
    index: usize,
    active: Layout,
    loops: usize,
    input: Input,
    serial: u32,
    once: bool,
    emit: bool,
    speculative: bool,
    plan_storage: bool,
    window: Option<ui::Window<'a>>,
    body: Body,
}

impl<'a> Lower<'a> {
    fn new(
        records: &'a crate::records::Records,
        functions: &'a [Function<'a>],
        symbols: &'a HashMap<&'a str, usize>,
        emit: bool,
    ) -> Self {
        Self {
            records,
            functions,
            symbols,
            instances: None,
            scopes: vec![HashMap::default()],
            index: 0,
            active: Layout::default(),
            loops: 0,
            input: Input::Free,
            serial: 0,
            once: false,
            emit,
            speculative: false,
            plan_storage: true,
            window: None,
            body: Body::default(),
        }
    }
}

pub fn lower(
    index: usize,
    records: &crate::records::Records,
    functions: &[Function],
    symbols: &HashMap<&str, usize>,
    instances: &Instances,
    emit: bool,
    plan_storage: bool,
) -> Result<Body> {
    let f = &functions[index];
    let mut c = Lower::new(records, functions, symbols, emit);
    c.index = index;
    c.instances = Some(instances);
    c.plan_storage = plan_storage;
    c.once = !f.test && f.name == "main";
    for (i, p) in f.params.iter().enumerate() {
        let name = c.code(format_args!("p{i}"));
        let local = match p.mode {
            Mode::Value => Local::Scalar(Value::new(p.ty, name), false),
            Mode::List | Mode::Dict => {
                c.modern("lists and dicts as parameters");
                if p.mode == Mode::List {
                    Local::List(Origin::Parameter(i), p.ty)
                } else {
                    Local::Dict(Origin::Parameter(i), name)
                }
            }
            m => Local::Buf(Rc::new(Buffer {
                root: Origin::Parameter(i),
                name,
                len: c.code(format_args!("n{i}")),
                known: None,
                ty: p.ty,
                writable: m == Mode::Write,
                bit: (p.ty == Ty::Bool).then(|| c.code(format_args!("bit{i}"))),
            })),
        };
        c.scopes[0].insert(p.name, local);
    }
    if emit {
        writeln!(c.body.code, "{} {{", f.prototype(index)).unwrap();
    }
    let expected = if f.script { Ty::Unit } else { f.ret };
    let result = c.sequence(&f.body, Some(expected))?;
    result.ty.expect(expected, f.body.last().unwrap().span)?;
    if f.script {
        c.line("return 0;");
    } else if f.ret != Ty::Unit {
        c.line(format_args!("return {};", result.code));
    }
    c.line("}");
    Ok(c.body)
}

impl<'a> Lower<'a> {
    fn code(&self, value: impl std::fmt::Display) -> String {
        if self.emit {
            value.to_string()
        } else {
            String::new()
        }
    }

    fn line(&mut self, line: impl std::fmt::Display) {
        if self.emit {
            writeln!(self.body.code, "{line}").unwrap();
        }
    }

    fn id(&mut self) -> String {
        if !self.emit {
            return String::new();
        }
        self.serial += 1;
        format!("v{}", self.serial)
    }

    fn eval(&mut self, ty: Ty, expr: impl std::fmt::Display) -> Value {
        if !self.emit {
            return Value::new(ty, String::new());
        }
        if ty == Ty::Unit {
            self.line(format_args!("{expr};"));
            return Value::unit();
        }
        let name = self.id();
        self.line(format_args!("{} {name} = {expr};", ty.c()));
        Value::new(ty, name)
    }

    fn guard(&mut self, ok: impl std::fmt::Display, code: &str, span: Span) {
        if self.speculative {
            self.line(format_args!("if (!({ok})) return 0;"));
            return;
        }
        self.line(format_args!(
            "if (!({ok})) L_TRAP(\"{code}@{}\");",
            span.start
        ));
    }

    fn lookup(&self, name: &str) -> Option<&Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }
    fn bind(&mut self, node: &'a Node<'a>, local: Local) -> Result<()> {
        let name = node.name()?;
        if name == "_" {
            return Ok(());
        }
        if self.lookup(name).is_some() {
            return Err(node
                .span
                .err("E_DUP", format!("binding '{name}' is already in scope")));
        }
        self.scopes.last_mut().unwrap().insert(name, local);
        Ok(())
    }

    fn buffer(&mut self, node: &'a Node<'a>, write: bool) -> Result<Buffer> {
        if let Form::Text(s) = &node.form {
            if write {
                return Err(node.span.err("E_READONLY", "immutable text"));
            }
            return Ok(self.string(node, s));
        }
        if matches!(node.form, Form::List(_)) {
            if let ("arg", [i]) = node.call()?
                && !self.own("arg")
            {
                if write {
                    return Err(node.span.err("E_READONLY", "arguments are read-only"));
                }
                return self.argument(i, node.span);
            }
            if let (op @ ("word" | "part"), args) = node.call()?
                && !self.own(op)
            {
                if write {
                    return Err(node.span.err("E_READONLY", "a part of a text is read-only"));
                }
                return self.cut(op, args, node.span);
            }
            if let ("key", [d, i]) = node.call()?
                && !self.own("key")
            {
                if write {
                    return Err(node.span.err("E_READONLY", "keys are read-only"));
                }
                return self.key(d, i);
            }
            if self.is_view(node) && !matches!(node.call(), Ok(("slice", _))) {
                if write {
                    return Err(node.span.err("E_READONLY", "a chosen text is read-only"));
                }
                return self.chosen(node);
            }
            let ("slice", [source, first, end]) = node.call()? else {
                return Err(node
                    .span
                    .err("E_BUFFER", "expected a name or (slice buffer start end)"));
            };
            let b = self.buffer(source, write)?;
            let lo = self.typed(first, U64)?.code;
            let hi = self.typed(end, U64)?.code;
            let known = match (
                first.atom().ok().and_then(int_literal),
                end.atom().ok().and_then(int_literal),
            ) {
                (Some(a), Some(z)) => {
                    if a > z || b.known.is_some_and(|len| z > len as i128) {
                        return Err(node.span.err("E_BOUNDS", "invalid slice range"));
                    }
                    Some((z - a) as u64)
                }
                _ => None,
            };
            self.guard(
                format_args!("{lo} <= {hi} && {hi} <= {}", b.len),
                "R_BOUNDS",
                node.span,
            );
            let len = self.eval(U64, format_args!("{hi} - {lo}")).code;
            if let Some(bit) = &b.bit {
                let offset = self.eval(U64, format_args!("{bit} + {lo}")).code;
                return Ok(Buffer {
                    bit: Some(offset),
                    len,
                    known,
                    ..b
                });
            }
            return Ok(Buffer {
                name: self.code(format_args!("({} + {lo})", b.name)),
                len,
                known,
                ..b
            });
        }
        let id = node.name()?;
        match self.lookup(id) {
            Some(Local::Buf(b)) if matches!(&self.input, Input::Borrowed(root) if root == &b.root) => {
                Err(node
                    .span
                    .err("E_ALIAS", "input buffer is borrowed by for_u64"))
            }
            Some(Local::Buf(b)) if write && !b.writable => Err(node
                .span
                .err("E_READONLY", format!("cannot write to '{id}'"))),
            Some(Local::Buf(b)) => Ok(b.as_ref().clone()),
            Some(Local::List(..)) => {
                let (root, ty) = self.listed(node)?;
                Ok(Buffer {
                    root,
                    name: String::new(),
                    len: String::new(),
                    known: None,
                    ty,
                    writable: true,
                    bit: None,
                })
            }
            _ => Err(node
                .span
                .err("E_BUFFER", format!("expected a buffer, found '{id}'"))),
        }
    }

    fn storage(&mut self, ty: Ty, n: u64, zeroed: bool, span: Span) -> Result<String> {
        let clear = if zeroed { n } else { 0 };
        self.allocate(ty, n, clear, span, None)
    }

    /// Reserve `n` elements and clear the first `zeroed` of them.
    fn allocate(
        &mut self,
        ty: Ty,
        n: u64,
        zeroed: u64,
        span: Span,
        slot: Option<(&str, &mut Lifetimes)>,
    ) -> Result<String> {
        let (element, count) = if ty == Ty::Bool {
            self.body.packed_bits += n;
            (Ty::U(8), n.div_ceil(8))
        } else if matches!(ty, Ty::Named(_)) {
            self.modern("buffers of named types");
            let bytes = n * self.records.layout(ty).1;
            self.body.activation += bytes.next_multiple_of(16);
            (U64, bytes.div_ceil(8))
        } else {
            (ty, n)
        };
        let bytes = count * u64::from(element.bits() / 8);
        self.body.buffers += bytes;
        // Flags are not packed there.
        if !matches!(ty, Ty::Named(_)) {
            self.body.activation += (n * u64::from(ty.bits() / 8)).next_multiple_of(16);
        }
        if self.body.buffers > 0x7fff_ffff {
            return Err(span.err("E_LENGTH", "declared buffers exceed 2 GiB"));
        }
        if !self.plan_storage {
            return Ok(String::new());
        }
        let (offset, reused) = if let Some((id, plan)) = slot {
            plan.allocate(
                id,
                element,
                count as u32,
                &mut self.active,
                &mut self.body.peak,
            )
        } else {
            self.active
                .reserve(&mut self.body.peak, element, count as u32)
        };
        let name = self.id();
        let index = self.index;
        self.line(format_args!(
            "{} *const {name} = store{index}_{element} + {offset};",
            element.c()
        ));
        // The loader zeroes untouched main storage. Inputs expose only
        // bytes actually read, so private stream scratch needs no reset.
        if zeroed != 0 && (reused || !self.once || self.loops != 0) {
            let bytes = if zeroed == n {
                bytes
            } else {
                zeroed * u64::from(element.bits() / 8)
            };
            self.line(format_args!("l_zero({name}, {bytes}ULL);"));
        }
        Ok(name)
    }

    // Only named storage can be borrowed. No operation can return an alias.
    fn declaration(
        &mut self,
        node: &'a Node<'a>,
        rest: &'a [Node<'a>],
        plan: Option<&mut Lifetimes>,
        fuel: &mut usize,
    ) -> Result<bool> {
        if !matches!(&node.form,Form::List(v) if v.first().is_some_and(|n|n.is("let")||n.is("var")||n.is("buf")))
        {
            if !self.own("dict")
                && let Ok(("dict", args)) = node.call()
            {
                self.dict(args, node.span, plan)?;
                return Ok(true);
            }
            if !self.own("list")
                && let Ok(("list", args)) = node.call()
            {
                self.list(args, node.span)?;
                return Ok(true);
            }
            return Ok(false);
        }
        let (op, args) = node.call()?;
        if op == "buf" {
            let [id, t, count] = args else {
                return Err(node.span.err("E_ARITY", "use (buf name type length)"));
            };
            let ty = self.records.stored(t)?;
            let named = matches!(ty, Ty::Named(_));
            let n = int_literal(count.atom()?)
                .filter(|n| (1..=0x7fff_ffff).contains(n))
                .ok_or_else(|| {
                    count
                        .span
                        .err("E_LENGTH", "buffer needs a positive constant element count")
                })? as u64;
            let raw = id.name()?;
            let physical = if !named && self.plan_storage && !self.symbols.contains_key("sum") {
                opt::physical(rest, raw, ty, fuel)
            } else {
                ty
            };
            let saved = n * u64::from((ty.bits() - physical.bits()) / 8);
            self.body.narrowed += saved;
            self.body.buffers += saved;
            let skip = ty != Ty::Bool && !named && opt::overwritten(rest.first(), raw, n);
            if skip {
                self.body.zero_elided += n * u64::from(physical.bits() / 8);
            }
            let clear = if skip { 0 } else { n };
            let name = self.allocate(physical, n, clear, count.span, plan.map(|p| (raw, p)))?;
            self.bind(
                id,
                Local::Buf(Rc::new(Buffer {
                    root: Origin::Site(id.span.start),
                    name,
                    ty,
                    len: self.code(format_args!("{n}ULL")),
                    known: Some(n),
                    writable: true,
                    bit: (ty == Ty::Bool).then(|| self.code("0ULL")),
                })),
            )?;
        } else {
            let [id, init] = args else {
                return Err(node.span.err("E_ARITY", format!("use ({op} name value)")));
            };
            if op == "let"
                && let Form::Text(s) = &init.form
            {
                self.bind(id, Local::Buf(Rc::new(self.string(init, s))))?;
                return Ok(true);
            }
            // A named view borrows its buffer like the slice itself does.
            if op == "let" && matches!(init.form, Form::List(_)) && self.is_view(init) {
                let view = self.buffer(init, false)?;
                self.bind(id, Local::Buf(Rc::new(view)))?;
                return Ok(true);
            }
            let v = self.scalar(init, None)?;
            // Scalar reads already snapshot mutable locals. Only a new var
            // needs distinct storage and must forget facts about its initializer.
            let binding = if op == "var" {
                self.eval(v.ty, v.code)
            } else {
                v
            };
            self.bind(id, Local::Scalar(binding, op == "var"))?;
        }
        Ok(true)
    }

    fn sequence(&mut self, nodes: &'a [Node<'a>], expected: Option<Ty>) -> Result<Value> {
        let saved = self.active;
        let mut lifetimes = None;
        let mut last = Value::unit();
        let mut fuel = 500_000;
        let mut i = 0;
        while i < nodes.len() {
            let n = &nodes[i];
            let end = i + 1 == nodes.len();
            if self.plan_storage
                && matches!(n.call(), Ok(("buf", [_, _, _]) | ("dict", [_, _, ..])))
                && lifetimes.is_none()
            {
                lifetimes = Some(Lifetimes::new(nodes, i));
            }
            last = if !end
                && let Some(plan) = &mut lifetimes
                && self.write_through(n, &nodes[i + 1], i, plan)?
            {
                plan.expire(i, &mut self.active);
                i += 1;
                Value::unit()
            } else if self.declaration(n, &nodes[i + 1..], lifetimes.as_mut(), &mut fuel)? {
                Value::unit()
            } else if !end && self.fuse(n, &nodes[i + 1])? {
                if let Some(plan) = &mut lifetimes {
                    plan.expire(i, &mut self.active);
                }
                i += 1;
                Value::unit()
            } else {
                self.expr(n, if end { expected } else { statement(n) })?
            };
            if !end && last.ty != Ty::Unit {
                return Err(n.span.err(
                    "E_UNUSED",
                    "unused value, drop it with (let _ ...) or return it",
                ));
            }
            if let Some(plan) = &mut lifetimes {
                plan.expire(i, &mut self.active);
            }
            i += 1;
        }
        // Buffers cannot escape this lexical scope. Scalar loads have
        // already been evaluated into temporaries before the next reuse.
        self.active = saved;
        Ok(last)
    }

    fn scalar(&mut self, n: &'a Node<'a>, expected: Option<Ty>) -> Result<Value> {
        let v = self.expr(n, expected)?;
        if v.ty == Ty::Unit {
            return Err(n.span.err("E_TYPE", "expected a value, found void"));
        }
        Ok(v)
    }
    fn typed(&mut self, n: &'a Node<'a>, ty: Ty) -> Result<Value> {
        let v = self.expr(n, Some(ty))?;
        v.ty.expect(ty, n.span)?;
        Ok(v)
    }

    fn expr(&mut self, n: &'a Node<'a>, expected: Option<Ty>) -> Result<Value> {
        match &n.form {
            &Form::Atom(s) if s == "true" || s == "false" => {
                return Ok(Value::new(
                    Ty::Bool,
                    self.code(if s == "true" { "1" } else { "0" }),
                ));
            }
            &Form::Atom(s) if is_literal(s) => {
                let (ty, code) = literal(s, expected, n.span, self.emit)?;
                return Ok(Value::new(ty, code));
            }
            &Form::Atom(s) => {
                return match self.lookup(s).cloned() {
                    Some(Local::Scalar(v, false)) => Ok(v),
                    Some(Local::Scalar(v, true)) => Ok(self.eval(v.ty, v.code)),
                    Some(Local::Dict(..)) => Err(n
                        .span
                        .err("E_BUFFER", "a dict cannot be copied or returned")),
                    Some(Local::Buf(_) | Local::List(..)) => Err(n
                        .span
                        .err("E_BUFFER", "buffer cannot be copied or returned")),
                    None => match expected.and_then(|t| Some((t, self.records.tag(t, s)?))) {
                        // Where an enum is expected, its variants need no more words.
                        Some((ty, i)) => Ok(Value::new(ty, self.code(i))),
                        None => {
                            let known = match expected.and_then(|t| self.records.shape(t)) {
                                Some(crate::records::Shape::Enum(tags)) => {
                                    format!(", expected {}", tags.join(", "))
                                }
                                _ => String::new(),
                            };
                            let text = format!("unknown binding '{s}'{known}");
                            Err(n.span.err("E_NAME", text))
                        }
                    },
                };
            }
            Form::Text(_) => {
                return Err(n
                    .span
                    .err("E_TYPE", "text literals are only valid in print"));
            }
            Form::List(_) => {}
        }
        let (op, args) = n.call()?;
        let span = n.span;
        if self.own(op) {
            return self.call(op, args, span);
        }
        match expected {
            Some(Ty::Unit) if matches!(op, "copy" | "slot" | "push" | "pop") => {
                self.expr(n, None)?;
                return Ok(Value::unit());
            }
            Some(ty) if ty != Ty::Unit && self.leaves(n) => {
                // Nothing reads this value, but the surrounding form needs one.
                self.typed(n, Ty::Unit)?;
                let v = self.id();
                self.line(format_args!("{} {v};", ty.c()));
                return Ok(Value::new(ty, v));
            }
            _ => {}
        }
        if self.loops != 0 && matches!(op, "print" | "print_hex" | "write") {
            self.body.repeat_output = true;
        }
        match (op, args) {
            (
                "utf8_len" | "utf8_valid" | "text_eq" | "text_lt" | "copy" | "file_write"
                | "file_read" | "dir_create" | "dir_list" | "json_get" | "json_quote"
                | "json_unquote" | "json_valid" | "http_get" | "sql_i64" | "key_save" | "key_load"
                | "key_remove" | "compress" | "decompress",
                _,
            ) => return self.service(op, args, span),
            ("new" | "field" | "variant" | "ok" | "err" | "is_ok" | "unwrap" | "error", _) => {
                return self.record(op, args, span);
            }
            ("flush", []) => {
                self.body.effects |= OUTPUT;
                self.line("l_flush();");
            }
            (_, [place, x])
                if (op == "set" || update(op).is_some())
                    && matches!(place.call(), Ok(("get", [_, _]))) =>
            {
                let (b, index) = self.access(place.call()?.1, true)?;
                let v = match update(op) {
                    Some(base) => {
                        let old = self.element(&b, &index);
                        self.combine(base, old, place.span, x)?
                    }
                    None => self.typed(x, b.ty)?,
                };
                self.store(&b, &index, &v);
            }
            (_, [place, x])
                if (op == "set" || update(op).is_some())
                    && matches!(place.call(), Ok(("field", [_, _]))) =>
            {
                let to = self.place(place)?;
                let v = match update(op) {
                    Some(base) => self.combine(base, to.clone(), place.span, x)?,
                    None => self.typed(x, to.ty)?,
                };
                self.line(format_args!("{} = {};", to.code, v.code));
            }
            ("push" | "pop" | "clear" | "resize" | "append", _) => {
                return self.resizing(op, args, span);
            }
            ("slot" | "find", [d, key]) => {
                return self.slot(d, key, op == "slot", span);
            }
            (_, [id, x]) if op == "set" || update(op).is_some() => {
                let name = id.name()?;
                let dest = match self.lookup(name) {
                    Some(Local::Scalar(v, true)) => v.clone(),
                    Some(_) => return Err(id.span.err("E_MUT", format!("'{name}' is not a var"))),
                    _ => return Err(id.span.err("E_NAME", format!("unknown binding '{name}'"))),
                };
                let v = match update(op) {
                    Some(base) => self.binary(base, id, x, Some(dest.ty))?,
                    None => self.typed(x, dest.ty)?,
                };
                self.line(format_args!("{} = {};", dest.code, v.code));
            }
            ("do", body) => {
                self.scopes.push(HashMap::default());
                let v = self.sequence(body, expected)?;
                self.scopes.pop();
                return Ok(v);
            }
            ("sum", args) => return self.sum(args, span),
            ("count", [_, _, _] | [_, _, _, _]) => {
                return self.count_where(args, span);
            }
            ("filter" | "map", [id, source, expr]) => {
                return self.transform(op, id, source, expr);
            }
            ("find_eq", [a, x]) => {
                let b = self.searched(a)?;
                let value = self.typed(x, b.ty)?;
                return Ok(self.find_eq(&b, &value));
            }
            ("for", [id, source, body @ ..]) if !body.is_empty() && self.stream(source) => {
                let saved = self.active;
                let item = self.open_stream(source)?;
                self.scopes.push(HashMap::default());
                self.bind(id, item)?;
                self.loop_body(body, span)?;
                self.input = Input::Free;
                self.active = saved;
            }
            ("for", [id, source, body @ ..]) if !body.is_empty() && self.is_view(source) => {
                let b = self.buffer(source, false)?;
                self.each(id, &b)?;
                self.loop_body(body, span)?;
            }
            ("for", [id, start, end, body @ ..]) if !body.is_empty() => {
                if let Some(reduction) = count_loop(id, start, end, body)
                    && self.try_count_loop(reduction)?
                {
                    return Ok(Value::unit());
                }
                let mut lo = self.typed(start, U64)?;
                let hi = self.typed(end, U64)?;
                if let Some((target, acc)) = self.reduction(id, body) {
                    self.body.batches.push(target);
                    if self.emit {
                        lo = self.batch_prefix(target, &acc, lo, &hi);
                    }
                }
                let i = self.open_range(id, lo, &hi)?;
                let mut body = body;
                if self.emit
                    && let Some(filter) = self.bit_filter(&body[0], id, &i, &hi.code)
                {
                    self.line(filter);
                    // Keep original checked access for loops extending past the
                    // buffer. An early break may make such a loop valid.
                    self.loops += 1;
                    self.typed(&body[0], Ty::Unit)?;
                    self.loops -= 1;
                    self.line("}");
                    body = &body[1..];
                }
                self.loop_body(body, span)?;
            }
            ("for_u64", [id, a, body @ ..]) if !body.is_empty() => {
                if !matches!(self.input, Input::Free) {
                    return Err(span.err("E_EFFECT", "cannot nest stdin scanners"));
                }
                let buf = self.buffer(a, true)?;
                buf.ty.expect(Ty::U(8), a.span)?;
                self.guard(format_args!("{} != 0", buf.len), "R_BOUNDS", a.span);
                let item = self.open_digits(&buf.name, &buf.len, None, span);
                self.scopes.push(HashMap::default());
                self.bind(id, item)?;
                self.input = Input::Borrowed(buf.root);
                self.loop_body(body, span)?;
                self.input = Input::Free;
            }
            ("while", [cond, body @ ..]) if !body.is_empty() => {
                if self.emit
                    && let Some(prefix) = self.bit_fill_prefix(cond, body)
                {
                    self.line(prefix);
                }
                self.line("for (;;) {");
                // A condition can use (do ...) with local buffers on each iteration.
                self.loops += 1;
                let v = self.typed(cond, Ty::Bool)?;
                self.loops -= 1;
                self.line(format_args!("if (!({})) break;", v.code));
                self.scopes.push(HashMap::default());
                self.loop_body(body, span)?;
            }
            ("break" | "continue", []) => {
                if self.loops == 0 {
                    return Err(span.err("E_LOOP", format!("{op} outside a loop")));
                }
                self.line(format_args!("{op};"));
            }
            ("if", [cond, yes, tail @ ..]) if tail.len() <= 1 => {
                let check = self.typed(cond, Ty::Bool)?;
                if let [no] = tail {
                    let quiet = expected == Some(Ty::Unit);
                    if self.leaves(yes) && !self.leaves(no) {
                        self.line(format_args!("if ({}) {{", check.code));
                        self.typed(yes, Ty::Unit)?;
                        self.line("}");
                        if quiet && idle(no) {
                            return Ok(Value::unit());
                        }
                        return self.expr(no, expected);
                    }
                    if quiet && idle(yes) != idle(no) {
                        let (not, x) = if idle(yes) { ("!", no) } else { ("", yes) };
                        self.line(format_args!("if ({not}{}) {{", check.code));
                        let v = self.expr(x, expected)?;
                        self.line("}");
                        return Ok(Value::new(v.ty, ""));
                    }
                }
                let at = self.body.code.len();
                self.line(format_args!("if ({}) {{", check.code));
                let a = self.expr(yes, expected)?;
                let dst = self.id();
                if self.emit && a.ty != Ty::Unit {
                    self.body
                        .code
                        .insert_str(at, &format!("{} {dst};\n", a.ty.c()));
                    self.line(format_args!("{dst} = {};", a.code));
                }
                if let Some(no) = tail.first() {
                    self.line("} else {");
                    let b = self.typed(no, a.ty)?;
                    if a.ty != Ty::Unit {
                        self.line(format_args!("{dst} = {};", b.code));
                    }
                } else if a.ty != Ty::Unit {
                    return Err(span.err("E_BRANCH", "value-producing if needs an else branch"));
                }
                self.line("}");
                if a.ty != Ty::Unit {
                    return Ok(Value::new(a.ty, dst));
                }
            }
            ("and" | "or", [first, _, ..]) => {
                let a = self.typed(first, Ty::Bool)?;
                let dst = self.eval(Ty::Bool, a.code);
                let not = if op == "or" { "!" } else { "" };
                for x in &args[1..] {
                    self.line(format_args!("if ({not}{}) {{", dst.code));
                    let b = self.typed(x, Ty::Bool)?;
                    self.line(format_args!("{} = {};\n}}", dst.code, b.code));
                }
                return Ok(dst);
            }
            ("cond", _) => return self.cond(args, expected, span),
            ("return", _) => self.leave(args, span)?,
            ("exit", [x]) => {
                let v = self.typed(x, I32)?;
                self.body.effects |= OUTPUT;
                self.line(format_args!("l_flush(); l_exit((unsigned){});", v.code));
            }
            ("parse", [t, view]) => return self.parse(t, view, span),
            ("sort", [a]) => self.sort(a)?,
            ("sort", [a, x, y, less]) => self.arrange(a, [x, y], less)?,
            (crate::expand::COVERED, [x, cases @ ..]) => self.covered(x, cases, span)?,
            ("arg_count", []) => {
                self.body.effects |= ARGS;
                return Ok(self.eval(U64, "l_arg_count()"));
            }
            ("assert", [x]) => {
                let b = self.typed(x, Ty::Bool)?;
                self.guard(b.code, "R_ASSERT", span);
            }
            ("len", [a]) if let Some((_, d)) = self.as_dict(a) => {
                let d = d.to_owned();
                return Ok(self.eval(U64, format_args!("{d}[L_LEN]")));
            }
            ("len", [a]) => return Ok(Value::new(U64, self.buffer(a, false)?.len)),
            ("count_eq", [a, x]) => {
                let b = self.searched(a)?;
                let value = self.typed(x, b.ty)?;
                return Ok(self.count_eq(&b, &value));
            }
            ("slice", _) => {
                return Err(span.err("E_BUFFER", "a slice can only be used as a buffer operand"));
            }
            ("get", [_, _]) => {
                let (b, index) = self.access(args, false)?;
                return Ok(self.element(&b, &index));
            }
            ("put", [_, _, x]) => {
                let (b, index) = self.access(&args[..2], true)?;
                let v = self.typed(x, b.ty)?;
                self.store(&b, &index, &v);
            }
            ("read", [a]) => {
                if !matches!(self.input, Input::Free) {
                    return Err(span.err("E_EFFECT", "stdin is already in use"));
                }
                let b = self.buffer(a, true)?;
                b.ty.expect(Ty::U(8), a.span)?;
                self.body.effects |= INPUT;
                return Ok(self.eval(U64, format_args!("l_read({}, {})", b.name, b.len)));
            }
            ("write", [a, tail @ ..]) if tail.len() <= 1 => {
                let b = self.buffer(a, false)?;
                b.ty.expect(Ty::U(8), a.span)?;
                let count = if let [k] = tail {
                    let count = self.typed(k, U64)?.code;
                    self.guard(format_args!("{count} <= {}", b.len), "R_BOUNDS", k.span);
                    count
                } else {
                    b.len
                };
                self.body.effects |= OUTPUT;
                self.line(format_args!("l_write(1, {}, {count});", b.name));
            }
            ("print", _) => self.print(1, args)?,
            ("eprint", _) => self.print(2, args)?,
            ("parallel_sum", [name, lo, hi, rest @ ..]) if rest.len() <= 1 => {
                let j = self.worker(name)?;
                let a = self.typed(lo, U64)?;
                let b = self.typed(hi, U64)?;
                let count = if let [limit] = rest {
                    limit
                        .atom()
                        .ok()
                        .and_then(int_literal)
                        .filter(|n| (1..=16).contains(n))
                        .ok_or_else(|| limit.span.err("E_LENGTH", "expected 1 to 16 workers"))?
                } else {
                    4
                };
                return Ok(self.eval(
                    U64,
                    format_args!("l_parallel(f{j},{},{},{count})", a.code, b.code),
                ));
            }
            ("app" | "windows", _) => {
                return self.desktop(op == "windows", args, span);
            }
            (
                "open_file" | "save_file" | "selection" | "refresh" | "sys_cpu" | "sys_ram"
                | "start_job",
                _,
            ) => return self.desktop_op(op, args, span),
            ("window", _) => return self.window(args, span),
            ("show" | "show_hex" | "read_text" | "close", _) => {
                return self.widget(op, args, span);
            }
            (
                "aes_seal" | "aes_open" | "sha256" | "hmac_sha256" | "random_bytes" | "print_hex"
                | "wipe",
                _,
            ) => {
                return self.crypto(op, args, span);
            }
            ("ctz" | "clz" | "popcnt", [x]) => {
                let v = self.scalar(x, None)?;
                if !v.ty.integer() {
                    return Err(x.span.err("E_TYPE", "bit counts require an integer"));
                }
                if !self.emit {
                    return Ok(Value::new(U64, ""));
                }
                let bits = v.ty.bits();
                let raw = format!("((uint{bits}_t){})", v.code);
                let e = match op {
                    "ctz" => format!("({raw} ? __builtin_ctzll({raw}) : {bits})"),
                    "clz" => format!("({raw} ? __builtin_clzll({raw}) - (64 - {bits}) : {bits})"),
                    _ => format!("__builtin_popcountll({raw})"),
                };
                let mut count = self.eval(U64, e);
                if bits == 64 && op != "popcnt" {
                    count.zero_count_source = Some(v.code.into_boxed_str());
                }
                return Ok(count);
            }
            ("not", [x]) => {
                let v = self.typed(x, Ty::Bool)?;
                return Ok(self.eval(Ty::Bool, format_args!("!{}", v.code)));
            }
            ("neg" | "bitnot" | "-", [x]) => {
                let v = self.scalar(x, expected)?;
                if v.ty.float() && op != "bitnot" {
                    return Ok(self.eval(v.ty, format_args!("-({})", v.code)));
                }
                if !v.ty.integer() {
                    return Err(span.err("E_TYPE", "expected an integer"));
                }
                let sign = if op == "bitnot" { "~" } else { "-" };
                return Ok(self.eval(
                    v.ty,
                    format_args!("({})({sign}(uint64_t){})", v.ty.c(), v.code),
                ));
            }
            ("abs" | "sqrt", [x]) => {
                let want = if op == "sqrt" {
                    root(expected)
                } else {
                    expected
                };
                let v = self.scalar(x, want)?;
                let (t, x) = (v.ty, x.span);
                let code = match t {
                    Ty::F(64) => format!(
                        "__builtin_{}({})",
                        if op == "abs" { "fabs" } else { op },
                        v.code
                    ),
                    Ty::F(_) => format!(
                        "__builtin_{}f({})",
                        if op == "abs" { "fabs" } else { op },
                        v.code
                    ),
                    Ty::I(_) if op == "abs" => {
                        format!(
                            "({0})({1} < 0 ? -(uint64_t){1} : (uint64_t){1})",
                            t.c(),
                            v.code
                        )
                    }
                    _ if op == "sqrt" => {
                        return Err(x.err("E_TYPE", format!("sqrt takes f32 or f64, not {t}")));
                    }
                    _ => {
                        let text = format!("abs takes a signed number, {t} is never negative");
                        return Err(x.err("E_TYPE", text));
                    }
                };
                return Ok(self.eval(t, code));
            }
            (
                "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>" | "==" | "!=" | "<"
                | "<=" | ">" | ">=" | "min" | "max",
                [a, b],
            ) => return self.binary(op, a, b, expected),
            ("+" | "-" | "*" | "&" | "|" | "^" | "min" | "max", [a, b, rest @ ..]) => {
                let mut v = self.binary(op, a, b, expected)?;
                for x in rest {
                    v = self.combine(op, v, a.span, x)?;
                }
                return Ok(v);
            }
            (_, [x]) if Ty::parse(op).is_some() => return self.cast(Ty::parse(op).unwrap(), x),
            (_, [a, b, rest @ ..]) if checked(op).is_some() => {
                let mut v = self.binary(op, a, b, expected)?;
                for x in rest {
                    v = self.combine(op, v, a.span, x)?;
                }
                return Ok(v);
            }
            _ if CORE.contains(&op)
                || SOFT.contains(&op)
                || Ty::parse(op).is_some()
                || !op.as_bytes()[0].is_ascii_alphabetic() && !op.starts_with('_') =>
            {
                return Err(span.err(
                    "E_ARITY",
                    format!("invalid form '{op}' with {}", arguments(args.len())),
                ));
            }
            _ => return self.call(op, args, span),
        }
        Ok(Value::unit())
    }

    /// A buffer whose elements can be compared.
    fn searched(&mut self, n: &'a Node<'a>) -> Result<Buffer> {
        let b = self.buffer(n, false)?;
        if !self.records.compares(b.ty) {
            return Err(n
                .span
                .err("E_TYPE", "only numbers, bools and enums compare"));
        }
        Ok(b)
    }
    /// What an assignment to a field changes, as an lvalue.
    fn place(&mut self, n: &'a Node<'a>) -> Result<Value> {
        match n.call() {
            Ok(("field", [object, key])) => {
                let of = self.place(object)?;
                let (i, ty) = self.field(of.ty, key)?;
                Ok(Value::new(ty, self.code(format_args!("{}.m{i}", of.code))))
            }
            Ok(("get", args @ [_, _])) => {
                let (b, index) = self.access(args, true)?;
                let code = self.code(format_args!("{}[{index}]", b.name));
                Ok(Value::new(b.ty, code))
            }
            _ => match self.lookup(n.name()?) {
                Some(Local::Scalar(v, true)) => Ok(v.clone()),
                _ => {
                    let text = "only a var, an element or one of their fields can change";
                    Err(n.span.err("E_MUT", text))
                }
            },
        }
    }

    /// Check one element access. The index is evaluated once.
    fn access(&mut self, args: &'a [Node<'a>], write: bool) -> Result<(Buffer, String)> {
        let [a, i] = args else { unreachable!() };
        let b = self.buffer(a, write)?;
        let index = self.typed(i, U64)?.code;
        let fixed = i.atom().ok().and_then(int_literal);
        match (fixed, b.known) {
            (Some(v), Some(len)) if v >= len as i128 => {
                let text = format!("index {v} outside length {len}");
                return Err(i.span.err("E_BOUNDS", text));
            }
            (Some(_), Some(_)) => self.body.checks_removed += 1,
            _ => self.guard(format_args!("{index} < {}", b.len), "R_BOUNDS", i.span),
        }
        Ok((b, index))
    }
    fn store(&mut self, b: &Buffer, index: &str, v: &Value) {
        let (name, v) = (&b.name, &v.code);
        match &b.bit {
            Some(bit) => self.line(format_args!("l_bit_put({name}, ({bit} + {index}), {v});")),
            None => self.line(format_args!("{name}[{index}] = {v};")),
        }
    }

    // A leading (if (get flags i) (continue)) or its negation can skip
    // whole runs of bits. Nothing else may execute on skipped iterations.
    fn bit_filter(&self, first: &Node, id: &Node, i: &str, end: &str) -> Option<String> {
        let ("if", [test, action]) = first.call().ok()? else {
            return None;
        };
        let ("continue", []) = action.call().ok()? else {
            return None;
        };
        let (get, skip) = match test.call().ok()? {
            ("not", [inner]) => (inner, 0),
            _ => (test, 1),
        };
        let ("get", [array, at]) = get.call().ok()? else {
            return None;
        };
        if !at.is(id.name().ok()?) {
            return None;
        }
        let Local::Buf(buf) = self.lookup(array.name().ok()?)? else {
            return None;
        };
        let (p, n, bit) = (&buf.name, &buf.len, buf.bit.as_ref()?);
        Some(format!(
            "if ({end} <= {n}) {{\n\
             {i} = l_skip_bits({p}, {bit}+{i}, {bit}+{end}, {skip}) - {bit};\n\
             if ({i} == {end}) break;\n\
             }} else {{"
        ))
    }

    // Keep the original loop for type checking, bounds traps, tails and strides
    // that can wrap. Only read side-effect-free, invariant scalar operands here.
    fn bit_fill_prefix(&self, cond: &Node, body: &[Node]) -> Option<String> {
        let ("<", [counter, bound]) = cond.call().ok()? else {
            return None;
        };
        let [store, update] = body else { return None };
        let ("put", [array, at, flag]) = store.call().ok()? else {
            return None;
        };
        let (dst, delta) = addition(update)?;
        let id = counter.name().ok()?;
        if !at.is(id) || dst != id || !(flag.is("true") || flag.is("false")) {
            return None;
        }
        let Local::Scalar(index, true) = self.lookup(id)? else {
            return None;
        };
        let Local::Buf(buf) = self.lookup(array.name().ok()?)? else {
            return None;
        };
        if index.ty != U64 || !buf.writable {
            return None;
        }
        let bit = buf.bit.as_ref()?;
        let invariant = |n: &Node| -> Option<String> {
            if let Ok(("len", [a])) = n.call()
                && let Local::Buf(b) = self.lookup(a.name().ok()?)?
            {
                return Some(b.len.clone());
            }
            let atom = n.atom().ok()?;
            if let Some(value) = int_literal(atom) {
                return Some(format!("{}ULL", u64::try_from(value).ok()?));
            }
            match self.lookup(atom)? {
                Local::Scalar(v, _) if atom != id && v.ty == U64 => Some(v.code.clone()),
                _ => None,
            }
        };
        let (limit, step) = (invariant(bound)?, invariant(delta)?);
        let (j, p, n, value) = (&index.code, &buf.name, &buf.len, u8::from(flag.is("true")));
        Some(format!(
            "if ({j} < {limit} && {limit} <= {n}) \
             {j} = l_fill_words({p}, {bit}+{j}, {bit}+{limit}, {step}, {value}) - {bit};"
        ))
    }

    // The accumulator is the sole write, and the bound and needle are invariant.
    fn try_count_loop(&mut self, r: CountLoop<'a>) -> Result<bool> {
        if matches!(&self.input, Input::Borrowed(_)) {
            return Ok(false);
        }
        let Some(Local::Scalar(acc, true)) = self.lookup(r.accumulator).cloned() else {
            return Ok(false);
        };
        if acc.ty != U64 || self.lookup(r.index).is_some() {
            return Ok(false);
        }
        let Some(Local::Buf(buf)) = self.lookup(r.source).cloned() else {
            return Ok(false);
        };
        if !self.records.compares(buf.ty) {
            return Ok(false);
        }
        let Some(key) = r.key else {
            if buf.ty != Ty::U(8) {
                return Ok(false);
            }
            let n = self.sum_buffer(&buf);
            self.line(format_args!("{} += {};", acc.code, n.code));
            return Ok(true);
        };
        let needle = key.atom()?;
        if !(needle == "true"
            || needle == "false"
            || is_literal(needle)
            || matches!(self.lookup(needle), Some(Local::Scalar(_, false))))
        {
            return Ok(false);
        }
        let key = self.typed(key, buf.ty)?;
        if r.search {
            let pos = self.find_eq(&buf, &key);
            self.line(format_args!(
                "if ({0} < {1}) {2} = {0};",
                pos.code, buf.len, acc.code
            ));
            return Ok(true);
        }
        let n = self.count_eq(&buf, &key);
        if r.invert {
            self.line(format_args!("{} += {} - {};", acc.code, buf.len, n.code));
        } else {
            self.line(format_args!("{} += {};", acc.code, n.code));
        }
        Ok(true)
    }

    fn count_eq(&mut self, b: &Buffer, x: &Value) -> Value {
        let (p, n, key) = (&b.name, &b.len, &x.code);
        if let Some(bit) = &b.bit {
            let ones = self.eval(U64, format_args!("l_count_bits({p}, {bit}, {n})"));
            return self.eval(U64, format_args!("{key} ? {0} : {n} - {0}", ones.code));
        }
        if b.ty.bits() == 8 {
            self.body.byte_counts += 1;
            return self.eval(
                U64,
                format_args!("l_count_u8((const uint8_t *){p}, {n}, (uint8_t){key})"),
            );
        }
        let j = self.id();
        let total = self.eval(U64, "0");
        self.line(format_args!(
            "for (uint64_t {j}=0; {j}<{n}; ++{j}) {} += {p}[{j}] == {key};",
            total.code
        ));
        total
    }

    fn loop_body(&mut self, body: &'a [Node<'a>], span: Span) -> Result<()> {
        self.loops += 1;
        self.sequence(body, Some(Ty::Unit))?
            .ty
            .expect(Ty::Unit, span)?;
        self.loops -= 1;
        self.scopes.pop();
        self.line("}");
        Ok(())
    }

    fn worker(&mut self, name: &Node) -> Result<usize> {
        let Some(&j) = self.symbols.get(name.name()?) else {
            return Err(name.span.err("E_FN", "unknown worker function"));
        };
        let f = &self.functions[j];
        if f.ret != U64
            || !matches!(
                f.params.as_slice(),
                [Param {
                    ty: U64,
                    mode: Mode::Value,
                    ..
                }]
            )
        {
            return Err(name
                .span
                .err("E_TYPE", "expected a worker taking and returning u64"));
        }
        self.body.calls.push(Call {
            target: j,
            span: name.span,
            stdin_borrowed: false,
            in_window: self.window.is_some(),
            worker: true,
            repeated: true,
        });
        self.body.features |= THREADS;
        self.body.effects |= TASK;
        Ok(j)
    }

    fn call(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Value> {
        let Some(&j) = self.symbols.get(op) else {
            return Err(span.err("E_FN", format!("unknown function '{op}'")));
        };
        if op == "main" {
            return Err(span.err("E_MAIN", "main cannot be called"));
        }
        let f = &self.functions[j];
        if args.len() != f.params.len() {
            return Err(span.err(
                "E_ARITY",
                format!(
                    "'{op}' expects {}, got {}",
                    arguments(f.params.len()),
                    args.len()
                ),
            ));
        }
        let mut loans = HashMap::default();
        let mut values = vec![Vec::new(); args.len()];
        let mut binds = Binds::new();
        // A bare number takes the type that the other arguments decide.
        let bare = |i: &usize| {
            matches!(f.params[*i].ty, Ty::Any(_))
                && matches!(args[*i].form, Form::Atom(s) if is_literal(s))
        };
        let order = (0..args.len()).filter(|i| !bare(i));
        for i in order.chain((0..args.len()).filter(bare)) {
            let (p, a) = (&f.params[i], &args[i]);
            let ty = resolve(p.ty, &binds);
            let open = matches!(ty, Ty::Any(_));
            let found = if p.mode == Mode::Value {
                let arg = self.scalar(a, (!open).then_some(ty))?;
                if self.emit {
                    values[i].push(arg.code);
                }
                arg.ty
            } else {
                let (root, found, b) = match p.mode {
                    Mode::Dict => (self.table(a)?.0, ty, None),
                    Mode::List => {
                        let (root, ty) = self.listed(a)?;
                        (root, ty, None)
                    }
                    _ => {
                        let b = self.buffer(a, p.mode == Mode::Write)?;
                        (b.root, b.ty, Some(b))
                    }
                };
                if let Some(old) = loans.insert(root, p.mode)
                    && (old != Mode::Read || p.mode != Mode::Read)
                {
                    return Err(a.span.err(
                        "E_ALIAS",
                        "a writable buffer must be the only reference to that buffer in a call",
                    ));
                }
                if let Some(b) = b.filter(|_| self.emit) {
                    values[i].extend([b.name, b.len]);
                    values[i].extend(b.bit);
                }
                found
            };
            if let Ty::Any(c) = ty {
                binds.push((c, found));
            } else {
                found.expect(ty, a.span)?;
            }
        }
        let ret = resolve(f.ret, &binds);
        let j = if binds.is_empty() {
            j
        } else {
            binds.sort_unstable_by_key(|b| b.0);
            self.instance((j, binds))
        };
        self.body.calls.push(Call {
            target: j,
            span,
            stdin_borrowed: !matches!(self.input, Input::Free),
            in_window: self.window.is_some(),
            repeated: self.loops != 0,
            worker: false,
        });
        Ok(self.eval(ret, format_args!("f{j}({})", values.concat().join(","))))
    }

    /// The place of an instance, which may be a new one behind all functions.
    fn instance(&mut self, key: (usize, Binds)) -> usize {
        if let Some(j) = self.instances.and_then(|known| known.get(&key)) {
            return *j;
        }
        let wants = &mut self.body.wants;
        let k = wants.iter().position(|w| *w == key).unwrap_or_else(|| {
            wants.push(key);
            wants.len() - 1
        });
        self.functions.len() + k
    }

    fn binary(
        &mut self,
        op: &str,
        a: &'a Node<'a>,
        b: &'a Node<'a>,
        expected: Option<Ty>,
    ) -> Result<Value> {
        let cmp = matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">=");
        let x = self.scalar(a, if cmp { None } else { expected })?;
        self.combine(op, x, a.span, b)
    }

    fn combine(&mut self, op: &str, x: Value, left: Span, b: &'a Node<'a>) -> Result<Value> {
        let cmp = matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">=");
        let t = x.ty;
        let y = self.typed(b, t)?;
        if matches!(t, Ty::Named(_))
            && !(matches!(self.records.shape(t), Some(crate::records::Shape::Enum(_)))
                && matches!(op, "==" | "!="))
        {
            return Err(left.err("E_TYPE", "only enum equality supports named values"));
        }
        if (t == Ty::Bool && !matches!(op, "==" | "!="))
            || (t.float()
                && (checked(op).is_some() || matches!(op, "%" | "&" | "|" | "^" | "<<" | ">>")))
        {
            return Err(left.err("E_TYPE", format!("'{op}' is not defined for {t}")));
        }
        if !self.emit {
            return Ok(Value::new(if cmp { Ty::Bool } else { t }, ""));
        }
        let source = y.zero_count_source;
        let (x, y) = (x.code, y.code);
        if cmp {
            return Ok(self.eval(Ty::Bool, format_args!("({x} {op} {y})")));
        }
        if op == "max" || op == "min" {
            if let Ty::F(bits) = t {
                return Ok(self.eval(t, format_args!("l_{op}{bits}({x}, {y})")));
            }
            let m = if op == "max" { ">" } else { "<" };
            return Ok(self.eval(t, format_args!("({x} {m} {y} ? {x} : {y})")));
        }
        if t.float() {
            return Ok(self.eval(t, format_args!("({x} {op} {y})")));
        }
        if let Some(base) = checked(op) {
            let name = match base {
                "+" => "add",
                "-" => "sub",
                _ => "mul",
            };
            let v = self.id();
            self.line(format_args!("{} {v};", t.c()));
            let ok = format_args!("!__builtin_{name}_overflow({x}, {y}, &{v})");
            self.guard(ok, "R_OVERFLOW", b.span);
            return Ok(Value::new(t, v));
        }
        // Operations widen through unsigned arithmetic so overflow and narrow C
        // integer promotions cannot create undefined behavior.
        if op == "/" || op == "%" {
            self.guard(format_args!("{y} != 0"), "R_ZERO", b.span);
            if let Ty::I(n) = t {
                self.guard(
                    format_args!("{x} != INT{n}_MIN || {y} != -1"),
                    "R_DIV_OVERFLOW",
                    b.span,
                );
            }
            return Ok(self.eval(t, format_args!("({x} {op} {y})")));
        }
        if op == "<<" || op == ">>" {
            let valid = match source {
                Some(input) => format!("{input} != 0"),
                None => format!("(uint64_t){y} < {}", t.bits()),
            };
            self.guard(valid, "R_SHIFT", b.span);
            if op == ">>" && matches!(t, Ty::I(_)) {
                return Ok(self.eval(t, format_args!("({x} >> {y})")));
            }
        }
        Ok(self.eval(
            t,
            format_args!("({})((uint64_t){x} {op} (uint64_t){y})", t.c()),
        ))
    }

    fn cast(&mut self, to: Ty, x: &'a Node<'a>) -> Result<Value> {
        if to == Ty::Unit {
            return Err(x.span.err("E_TYPE", "cannot cast to void"));
        }
        let v = self.scalar(x, None)?;
        if matches!(v.ty, Ty::Named(_)) {
            return Err(x.span.err("E_TYPE", "cannot cast a named value"));
        }
        if v.ty.float() && to.integer() {
            let signed = matches!(to, Ty::I(_));
            let exp = to.bits() - u8::from(signed);
            let low = if signed {
                format!("-0x1p{exp}")
            } else {
                "0.0".into()
            };
            self.guard(
                format_args!("{0} >= {low} && {0} < 0x1p{exp}", v.code),
                "R_CAST",
                x.span,
            );
        }
        // Infinity and NaN are representable, other large values are not.
        if to == Ty::F(32) && v.ty == Ty::F(64) {
            self.guard(format_args!("l_narrows({0})", v.code), "R_CAST", x.span);
        }
        Ok(self.eval(to, format_args!("({}){}", to.c(), v.code)))
    }
}

struct CountLoop<'a> {
    index: &'a str,
    source: &'a str,
    accumulator: &'a str,
    key: Option<&'a Node<'a>>,
    invert: bool,
    search: bool,
}

// Only used for pure integer reductions and invariant bit-fill increments.
fn addition<'a>(update: &'a Node) -> Option<(&'a str, &'a Node<'a>)> {
    match update.call().ok()? {
        ("+=", [dst, add]) => Some((dst.name().ok()?, add)),
        ("set", [dst, add]) => {
            let ("+", [a, b]) = add.call().ok()? else {
                return None;
            };
            let name = dst.name().ok()?;
            if a.is(name) {
                Some((name, b))
            } else if b.is(name) {
                Some((name, a))
            } else {
                None
            }
        }
        _ => None,
    }
}

// Recognize a full-buffer sum, equality count or first-match search. Never hoist
// a call, another get, or an expression that may trap on an empty range.
fn count_loop<'a>(
    id: &'a Node,
    start: &Node,
    end: &'a Node,
    body: &'a [Node],
) -> Option<CountLoop<'a>> {
    if !start.is("0") {
        return None;
    }
    let index = id.name().ok()?;
    let ("len", [data]) = end.call().ok()? else {
        return None;
    };
    let source = data.name().ok()?;
    let [update] = body else {
        return None;
    };
    if let Ok(("if", [test, action])) = update.call()
        && let Ok(("==", [read, key])) = test.call()
        && let Ok(("get", [array, i])) = read.call()
        && array.is(source)
        && i.is(index)
        && key.atom().is_ok()
        && let Ok(("do", [store, stop])) = action.call()
        && let Ok(("set", [dst, value])) = store.call()
        && value.is(index)
        && matches!(stop.call(), Ok(("break", [])))
    {
        return Some(CountLoop {
            index,
            source,
            accumulator: dst.name().ok()?,
            key: Some(key),
            invert: false,
            search: true,
        });
    }
    let (accumulator, cast) = addition(update)?;
    let ("u64", [predicate]) = cast.call().ok()? else {
        return None;
    };
    let (read, key, invert) = match predicate.call().ok()? {
        (op @ ("==" | "!="), [read, key]) if key.atom().is_ok() => (read, Some(key), op == "!="),
        ("get", _) => (predicate, None, false),
        _ => return None,
    };
    let ("get", [array, i]) = read.call().ok()? else {
        return None;
    };
    if !array.is(source) || !i.is(index) {
        return None;
    }
    Some(CountLoop {
        index,
        source,
        accumulator,
        key,
        invert,
        search: false,
    })
}

fn arguments(n: usize) -> String {
    format!("{n} argument{}", if n == 1 { "" } else { "s" })
}
