//! Check names, types, effects and limits of one function. `ir/build.rs`
//! relies on every rule here and repeats none of them.
use crate::ir;
use crate::memory::{HashMap, HashSet};
use crate::records::{Records, Shape};
use crate::syntax::{Form, Node, Result, Span};
use crate::types::*;

mod data;
mod system;
mod text;
mod ui;

/// A handle taken from a read-only object could change what it refers to.
fn sealed(name: &str) -> String {
    format!(
        "'{name}' is read-only, read its fields, name a part with let or pass it to a (ro (box S)) parameter"
    )
}

/// The name at the start of a path of fields.
fn origin<'a>(mut n: &'a Node<'a>) -> &'a str {
    while let Ok((_, [x, ..])) = n.call() {
        n = x;
    }
    n.atom().unwrap_or_default()
}

/// A buffer keeps its identity under every slice and name.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Origin {
    Parameter(usize),
    Site(u32),
}

#[derive(Clone, Copy)]
struct Buffer {
    root: Origin,
    ty: Ty,
    known: Option<u64>,
    writable: bool,
}
impl Buffer {
    /// Text that cannot change, and whose length the program finds out.
    fn view(root: Origin) -> Self {
        Self {
            root,
            ty: Ty::U(8),
            known: None,
            writable: false,
        }
    }
}

#[derive(Clone, Copy)]
enum Local {
    /// A value, and whether it can change.
    Scalar(Ty, bool),
    /// An object that can only be read, or a struct taken from one.
    Look(Ty),
    Buf(Buffer),
    List(Origin, Ty),
    /// A list with shared objects that can only be read.
    Items(Origin, Ty),
    Dict(Origin, Option<Ty>),
}

enum Input {
    Free,
    Stream,
    Borrowed(Origin),
}

/// What the whole program needs to know about a checked function.
#[derive(Default, Clone)]
pub struct Body {
    pub effects: u16,
    pub uses: u8,
    /// Bytes of all declared buffers.
    pub buffers: u64,
    /// Bytes for one activation if the function can call itself.
    pub activation: u64,
    /// Upper bound for simultaneously held object blocks in one invocation.
    pub heap: u64,
    /// Direct local allocations that cannot escape, by position and type.
    pub sites: Vec<(u32, Ty)>,
    /// The most bytes in each list, if it has a limit, and growing dicts.
    pub lists: Vec<Option<u64>>,
    pub tables: u64,
    pub calls: Vec<Call>,
    /// Instances of generic functions that do not exist yet.
    pub wants: Vec<(usize, Binds)>,
    /// Whether it can write more than once, so that a buffer pays.
    pub repeats: bool,
}

#[derive(Clone)]
pub struct Call {
    pub target: usize,
    pub span: Span,
    pub stdin_borrowed: bool,
    pub in_window: bool,
    pub repeated: bool,
    pub thread: Thread,
}

/// Which thread runs a call.
#[derive(Clone, Copy, PartialEq)]
pub enum Thread {
    Same,
    /// A worker of a window, which shares the storage of the program.
    Worker,
    /// Part of a parallel call, with its own storage.
    Part,
}

/// Where each instance of a generic function is.
pub type Instances = HashMap<(usize, Binds), usize>;

struct Check<'a> {
    records: &'a Records,
    functions: &'a [Function<'a>],
    symbols: &'a HashMap<&'a str, usize>,
    instances: &'a Instances,
    scopes: Vec<HashMap<&'a str, Local>>,
    index: usize,
    loops: usize,
    input: Input,
    window: Option<ui::Window<'a>>,
    reassigned: HashSet<Ty>,
    /// List elements borrowed by an index, assignment or iteration.
    locked: Vec<Origin>,
    body: Body,
}

pub fn check(
    index: usize,
    records: &Records,
    functions: &[Function],
    symbols: &HashMap<&str, usize>,
    instances: &Instances,
) -> Result<Body> {
    let f = &functions[index];
    if let Some(native) = &f.native {
        return Ok(Body {
            effects: f.allow.unwrap_or(0),
            uses: if f.module.is_some() && native.library == "linux" {
                0
            } else {
                SYSTEM
            },
            ..Body::default()
        });
    }
    let mut c = Check {
        records,
        functions,
        symbols,
        instances,
        scopes: vec![HashMap::default()],
        index,
        loops: 0,
        input: Input::Free,
        window: None,
        reassigned: HashSet::default(),
        locked: Vec::new(),
        body: Body::default(),
    };
    for (i, p) in f.params.iter().enumerate() {
        let root = Origin::Parameter(i);
        let local = match p.mode {
            Mode::Value => Local::Scalar(p.ty, false),
            Mode::Look => Local::Look(p.ty),
            Mode::Items => Local::Items(root, p.ty),
            Mode::List => {
                if matches!(p.ty, Ty::Shared(_)) {
                    c.reassigned.insert(p.ty);
                }
                Local::List(root, p.ty)
            }
            Mode::Dict => Local::Dict(root, None),
            Mode::Map => Local::Dict(root, Some(p.ty)),
            mode => Local::Buf(Buffer {
                root,
                known: None,
                ty: p.ty,
                writable: mode == Mode::Write,
            }),
        };
        c.scopes[0].insert(p.name, local);
    }
    let expected = if f.script { Ty::Unit } else { f.ret };
    let found = c.sequence(&f.body, Some(expected))?;
    found.expect(expected, f.body.last().unwrap().span)?;
    // A callee can store a shared argument in a field that outlives this call.
    c.body
        .sites
        .retain(|&(_, ty)| records.fixed(ty) && ty != f.ret && !c.reassigned.contains(&ty));
    Ok(c.body)
}

impl<'a> Check<'a> {
    fn lookup(&self, name: &str) -> Option<Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name)).copied()
    }
    fn handle(&self, n: &Node) -> Option<Ty> {
        match self.lookup(n.atom().ok()?)? {
            Local::Scalar(t, _) if t.object().is_some() => Some(t),
            _ => None,
        }
    }
    /// The type of a path that starts at a read-only object. All that it
    /// reaches is read-only too, so no handle can leave it.
    fn look(&self, n: &Node) -> Result<Option<Ty>> {
        match n.call() {
            Ok(("field", [object, key])) if !self.own("field") => {
                let of = self.look(object)?;
                of.map(|t| self.field(t.object().unwrap_or(t), key))
                    .transpose()
            }
            Ok(("unbox", [x])) if !self.own("unbox") => Ok(self.look(x)?.and_then(Ty::object)),
            Ok(("get", [xs, _])) if !self.own("get") => Ok(self.items_of(xs)),
            _ => Ok(match n.atom().ok().and_then(|s| self.lookup(s)) {
                Some(Local::Look(t)) => Some(t),
                _ => None,
            }),
        }
    }
    fn items_of(&self, xs: &Node) -> Option<Ty> {
        match self.lookup(xs.atom().ok()?)? {
            Local::Items(_, ty) => Some(ty),
            _ => None,
        }
    }
    /// Check the index at the start of a read-only path, if there is one.
    fn enter(&mut self, mut n: &'a Node<'a>) -> Result<()> {
        while let Ok((op, [x, rest @ ..])) = n.call() {
            if let ("get", [i]) = (op, rest) {
                return self.access(x, i, false).map(drop);
            }
            n = x;
        }
        Ok(())
    }
    /// The type of an operand that is only read, and whether it is read-only.
    fn read(&mut self, n: &'a Node<'a>) -> Result<(Ty, bool)> {
        if let Some(t) = self.look(n)? {
            self.enter(n)?;
            return Ok((t, true));
        }
        let ty = match self.handle(n) {
            Some(t) => t,
            None => self.scalar(n, None)?,
        };
        Ok((ty, false))
    }
    /// The value read from `x`, unless it holds a handle that must stay there.
    fn part(&self, ty: Ty, look: bool, x: &Node) -> Result<Ty> {
        match look && self.records.managed(ty) {
            true => Err(x.span.err("E_READONLY", sealed(origin(x)))),
            false => Ok(ty),
        }
    }
    fn local_box(&self, n: &Node) -> Option<Ty> {
        let t @ Ty::Box(_) = self.handle(n)? else {
            return None;
        };
        let f = &self.functions[self.index];
        (!f.params.iter().any(|p| n.is(p.name))).then_some(t)
    }
    fn hold(&mut self, ty: Ty) {
        self.body.heap = self.body.heap.saturating_add(self.records.owned(ty));
    }
    fn fixed_binding(&self, n: &Node) -> bool {
        matches!(
            n.atom().ok().and_then(|s| self.lookup(s)),
            Some(Local::Scalar(_, false))
        )
    }
    fn allocated(&self, n: &Node) -> bool {
        n.call().is_ok_and(|(op, _)| op == "shared" || self.own(op))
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
    /// Whether the program defines a function with this name.
    fn own(&self, op: &str) -> bool {
        self.symbols.contains_key(op)
    }
    fn leaves(&self, n: &Node) -> bool {
        leaves(n, &|op: &str| self.own(op))
    }

    /// Account for a buffer of `n` elements.
    fn reserve(&mut self, ty: Ty, n: u64, span: Span) -> Result<()> {
        let bytes = n * self.records.layout(ty).1;
        self.body.buffers += bytes;
        self.body.activation += bytes.next_multiple_of(16);
        if self.body.buffers > 0x7fff_ffff {
            return Err(span.err("E_LENGTH", "declared buffers exceed 2 GiB"));
        }
        Ok(())
    }

    // Only named storage can be borrowed. No operation can return an alias.
    fn declaration(&mut self, node: &'a Node<'a>, quiet: bool) -> Result<bool> {
        let (op, args) = match node.call() {
            Ok((op @ ("let" | "var" | "buf"), args)) => (op, args),
            Ok((op @ ("dict" | "list"), args)) if !self.own(op) => (op, args),
            _ => return Ok(false),
        };
        match (op, args) {
            ("dict", _) => self.dict(args, node.span)?,
            ("list", _) => self.list(args, node.span)?,
            ("buf", [id, t, count]) => {
                let ty = self.records.stored(t)?;
                let n = int_literal(count.atom()?)
                    .filter(|n| (1..=0x7fff_ffff).contains(n))
                    .ok_or_else(|| {
                        count
                            .span
                            .err("E_LENGTH", "buffer needs a positive constant element count")
                    })? as u64;
                id.name()?;
                self.reserve(ty, n, count.span)?;
                let b = Buffer {
                    root: Origin::Site(id.span.start),
                    ty,
                    known: Some(n),
                    writable: true,
                };
                self.bind(id, Local::Buf(b))?;
            }
            ("buf", _) => return Err(node.span.err("E_ARITY", "use (buf name type length)")),
            ("let", [id, init])
                if matches!(init.form, Form::Text(_) | Form::List(_)) && self.is_view(init) =>
            {
                // A named view borrows its buffer like the slice itself does.
                let view = self.buffer(init, false)?;
                self.bind(id, Local::Buf(view))?;
            }
            ("let", [id, init])
                if let Some(ty) = self.look(init)?
                    && self.records.managed(ty) =>
            {
                self.enter(init)?;
                // A name for the object itself shares its owner, a part needs one.
                if init.list().is_ok() {
                    self.hold(ty);
                }
                self.bind(id, Local::Look(ty))?;
            }
            (_, [id, init]) => {
                let ty = self.scalar(init, None)?;
                // A nested block with a result can transfer its local to the caller.
                if ty.object().is_some()
                    && (quiet || self.scopes.len() == 1)
                    && !id.is("_")
                    && let Ok((head @ ("box" | "shared"), [_])) = init.call()
                    && !self.own(head)
                {
                    self.body.sites.push((init.span.start, ty));
                }
                // Allocations and call results already have a block. An alias
                // can keep an earlier iteration's object alive after a set.
                if !id.is("_")
                    && (!self.records.links(ty).is_empty()
                        || matches!(ty, Ty::Shared(_))
                            && !self.allocated(init)
                            && !(op == "let" && self.fixed_binding(init)))
                {
                    self.hold(ty);
                }
                self.bind(id, Local::Scalar(ty, op == "var"))?;
            }
            _ => return Err(node.span.err("E_ARITY", format!("use ({op} name value)"))),
        }
        Ok(true)
    }

    fn sequence(&mut self, nodes: &'a [Node<'a>], expected: Option<Ty>) -> Result<Ty> {
        let mut last = Ty::Unit;
        for (i, n) in nodes.iter().enumerate() {
            let end = i + 1 == nodes.len();
            last = if self.declaration(n, expected == Some(Ty::Unit))? {
                Ty::Unit
            } else if end
                && let Some(t) = self.local_box(n)
                && self.scopes.last().unwrap().contains_key(n.atom()?)
            {
                // Transfer a box out of the scope that owns it.
                t
            } else {
                self.expr(n, if end { expected } else { statement(n) })?
            };
            if !end && last != Ty::Unit {
                return Err(n.span.err(
                    "E_UNUSED",
                    "unused value, drop it with (let _ ...) or return it",
                ));
            }
        }
        Ok(last)
    }

    fn scalar(&mut self, n: &'a Node<'a>, expected: Option<Ty>) -> Result<Ty> {
        match self.expr(n, expected)? {
            Ty::Unit => Err(n.span.err("E_TYPE", "expected a value, found void")),
            ty => Ok(ty),
        }
    }
    fn typed(&mut self, n: &'a Node<'a>, ty: Ty) -> Result<Ty> {
        self.expr(n, Some(ty))?.expect(ty, n.span)?;
        Ok(ty)
    }

    fn atom(&self, s: &str, span: Span, expected: Option<Ty>) -> Result<Ty> {
        if s == "true" || s == "false" {
            return Ok(Ty::Bool);
        }
        if is_literal(s) {
            return Ok(number(s, expected, span)?.0);
        }
        let text = match self.lookup(s) {
            Some(Local::Scalar(Ty::Box(_), _)) => {
                return Err(span.err(
                    "E_ALIAS",
                    "a box has one owner, borrow it in a call or use unbox to copy the value",
                ));
            }
            Some(Local::Scalar(ty, _)) => return Ok(ty),
            Some(Local::Look(_)) => return Err(span.err("E_READONLY", sealed(s))),
            Some(Local::Dict(..)) => "a dict cannot be copied or returned",
            Some(_) => "buffer cannot be copied or returned",
            None => {
                // Where an enum is expected, its variants need no more words.
                let known = match expected.and_then(|t| Some((t, self.records.shape(t)?))) {
                    Some((ty, _)) if self.records.tag(ty, s).is_some() => return Ok(ty),
                    Some((_, Shape::Enum(tags))) => format!(", expected {}", tags.join(", ")),
                    _ => String::new(),
                };
                return Err(span.err("E_NAME", format!("unknown binding '{s}'{known}")));
            }
        };
        Err(span.err("E_BUFFER", text))
    }

    fn expr(&mut self, n: &'a Node<'a>, expected: Option<Ty>) -> Result<Ty> {
        let span = n.span;
        match &n.form {
            Form::Atom(s) => return self.atom(s, span, expected),
            Form::Text(_) => {
                return Err(span.err("E_TYPE", "text literals are only valid in print"));
            }
            Form::List(_) => {}
        }
        let (op, args) = n.call()?;
        if self.own(op) {
            return self.call(op, args, span);
        }
        match expected {
            Some(Ty::Unit) if matches!(op, "copy" | "slot" | "push" | "pop") => {
                self.expr(n, None)?;
                return Ok(Ty::Unit);
            }
            Some(ty) if ty != Ty::Unit && self.leaves(n) => {
                // Nothing reads this value, but the surrounding form needs one.
                self.typed(n, Ty::Unit)?;
                return Ok(ty);
            }
            _ => {}
        }
        if self.loops != 0 && matches!(op, "print" | "print_hex" | "write") {
            self.body.repeats = true;
        }
        match (op, args) {
            (
                "utf8_len" | "utf8_valid" | "text_eq" | "text_lt" | "copy" | "file_write"
                | "file_read" | "dir_create" | "dir_list" | "json_get" | "json_quote"
                | "json_unquote" | "json_valid" | "http_get" | "sql_i64" | "key_save" | "key_load"
                | "key_remove" | "compress" | "decompress",
                _,
            ) => return self.service(op, args, span),
            ("box" | "shared", [x]) => {
                let inner = self.scalar(x, None)?;
                let ty = self.records.handle(op, inner, span)?;
                self.hold(ty);
                return Ok(ty);
            }
            ("unbox", [x]) => {
                let (ty, look) = self.read(x)?;
                let inner = ty.object().ok_or_else(|| {
                    x.span
                        .err("E_TYPE", "unbox requires a box or shared object")
                })?;
                return self.part(inner, look, x);
            }
            ("new" | "field" | "variant" | "ok" | "err" | "is_ok" | "unwrap" | "error", _) => {
                return self.record(op, args, span);
            }
            ("flush", []) => self.body.effects |= OUTPUT,
            (_, [place, x]) if op == "set" || update(op).is_some() => {
                let locked = self.locked.len();
                let (ty, writable) = self.place(place, x)?;
                if !writable {
                    return Err(place
                        .span
                        .err("E_MUT", "only a var, an object or an element can change"));
                }
                if matches!(ty, Ty::Shared(_)) {
                    self.reassigned.insert(ty);
                }
                match update(op) {
                    Some(base) => self.combine(base, ty, place.span, x)?,
                    None => self.typed(x, ty)?,
                };
                self.locked.truncate(locked);
            }
            ("push" | "pop" | "clear" | "release" | "resize" | "append", _) => {
                return self.resizing(op, args, span);
            }
            ("insert" | "lookup", [d, key, x]) => {
                let (_, ty) = self.valued(d)?;
                self.slot(d, key)?;
                self.typed(x, ty)?;
                if op == "lookup" {
                    return Ok(ty);
                }
            }
            ("slot" | "find", [d, key]) => {
                if op == "slot" && self.valued(d).is_ok() {
                    return Err(d.span.err("E_TYPE", "use insert for a dict with values"));
                }
                return self.slot(d, key);
            }
            ("do", body) => {
                self.scopes.push(HashMap::default());
                let ty = self.sequence(body, expected)?;
                self.scopes.pop();
                return Ok(ty);
            }
            ("sum", args) => return self.sum(args, span),
            ("count", [_, _, _] | [_, _, _, _]) => return self.count(args, span),
            ("filter" | "map", [id, source, expr]) => {
                let b = self.buffer(source, true)?;
                self.each(id, b.ty)?;
                self.loops += 1;
                self.typed(expr, if op == "map" { b.ty } else { Ty::Bool })?;
                self.loops -= 1;
                self.scopes.pop();
                return Ok(if op == "map" { Ty::Unit } else { U64 });
            }
            ("find_eq" | "count_eq", [a, x]) => {
                let b = self.buffer(a, false)?;
                if !self.records.compares(b.ty) {
                    let text = "only numbers, bools and enums compare";
                    return Err(a.span.err("E_TYPE", text));
                }
                self.typed(x, b.ty)?;
                return Ok(U64);
            }
            ("for", [id, source, body @ ..]) if !body.is_empty() && self.stream(source) => {
                let item = self.open_stream(source)?;
                self.scopes.push(HashMap::default());
                self.bind(id, item)?;
                self.loop_body(body, span)?;
                self.input = Input::Free;
            }
            ("for", [id, source, body @ ..]) if !body.is_empty() && self.is_view(source) => {
                let locked = self.locked.len();
                let b = self.elements(source, false)?;
                self.item(id, source, b.ty)?;
                self.loop_body(body, span)?;
                self.locked.truncate(locked);
            }
            ("for", [id, start, end, body @ ..]) if !body.is_empty() => {
                self.range(id, start, end)?;
                self.loop_body(body, span)?;
            }
            ("for_u64", [id, a, body @ ..]) if !body.is_empty() => {
                if !matches!(self.input, Input::Free) {
                    return Err(span.err("E_EFFECT", "cannot nest stdin scanners"));
                }
                let b = self.bytes(a, true)?;
                self.body.effects |= INPUT;
                self.each(id, U64)?;
                self.input = Input::Borrowed(b.root);
                self.loop_body(body, span)?;
                self.input = Input::Free;
            }
            ("while", [cond, body @ ..]) if !body.is_empty() => {
                // A condition can use (do ...) with local buffers on each iteration.
                self.loops += 1;
                self.typed(cond, Ty::Bool)?;
                self.loops -= 1;
                self.scopes.push(HashMap::default());
                self.loop_body(body, span)?;
            }
            ("break" | "continue", []) => {
                if self.loops == 0 {
                    return Err(span.err("E_LOOP", format!("{op} outside a loop")));
                }
            }
            ("if", [cond, yes, tail @ ..]) if tail.len() <= 1 => {
                self.typed(cond, Ty::Bool)?;
                if let [no] = tail {
                    let quiet = expected == Some(Ty::Unit);
                    if self.leaves(yes) && !self.leaves(no) {
                        self.typed(yes, Ty::Unit)?;
                        if quiet && idle(no) {
                            return Ok(Ty::Unit);
                        }
                        return self.expr(no, expected);
                    }
                    if quiet && idle(yes) != idle(no) {
                        return self.expr(if idle(yes) { no } else { yes }, expected);
                    }
                }
                let ty = self.expr(yes, expected)?;
                if let [no] = tail {
                    self.typed(no, ty)?;
                } else if ty != Ty::Unit {
                    return Err(span.err("E_BRANCH", "value-producing if needs an else branch"));
                }
                return Ok(ty);
            }
            ("and" | "or", [_, _, ..]) => {
                for x in args {
                    self.typed(x, Ty::Bool)?;
                }
                return Ok(Ty::Bool);
            }
            ("cond", _) => return self.cond(args, expected, span),
            ("return", _) => self.leave(args, span)?,
            ("exit", [x]) => {
                self.typed(x, I32)?;
                self.body.effects |= OUTPUT;
            }
            ("parse", [t, view]) => return self.parse(t, view),
            ("sort", [a]) => {
                if matches!(self.buffer(a, true)?.ty, Ty::Named(_)) {
                    let text = "sort orders numbers and bools, use (sort b x y CONDITION) where x goes before y";
                    return Err(a.span.err("E_TYPE", text));
                }
            }
            ("sort", [a, x, y, less]) => self.arrange(a, [x, y], less)?,
            (crate::expand::COVERED, [x, cases @ ..]) => self.covered(x, cases, span)?,
            ("arg_count", []) => {
                self.body.effects |= ARGS;
                return Ok(U64);
            }
            ("assert", [x]) => {
                self.typed(x, Ty::Bool)?;
            }
            ("len", [a]) => {
                if self.as_dict(a).is_none() && self.owned_list(a).is_none() {
                    self.buffer(a, false)?;
                }
                return Ok(U64);
            }
            ("slice", _) => {
                return Err(span.err("E_BUFFER", "a slice can only be used as a buffer operand"));
            }
            ("get", [a, i]) => {
                let ty = self.access(a, i, false)?;
                return self.part(ty, self.items_of(a).is_some(), a);
            }
            ("put", [a, i, x]) => {
                let locked = self.locked.len();
                let ty = self.access(a, i, true)?;
                self.typed(x, ty)?;
                self.locked.truncate(locked);
            }
            ("read", [a]) => {
                if !matches!(self.input, Input::Free) {
                    return Err(span.err("E_EFFECT", "stdin is already in use"));
                }
                self.bytes(a, true)?;
                self.body.effects |= INPUT;
                return Ok(U64);
            }
            ("write", [a, tail @ ..]) if tail.len() <= 1 => {
                self.bytes(a, false)?;
                if let [k] = tail {
                    self.typed(k, U64)?;
                }
                self.body.effects |= OUTPUT;
            }
            ("print" | "eprint", _) => {
                self.body.effects |= OUTPUT;
                self.items(args)?;
                self.body.repeats |= args.len() > 1 && op == "print";
            }
            ("parallel_sum", [name, lo, hi, rest @ ..]) if rest.len() <= 1 => {
                self.worker(name, Thread::Part)?;
                self.typed(lo, U64)?;
                self.typed(hi, U64)?;
                if let [limit] = rest {
                    let n = limit.atom().ok().and_then(int_literal);
                    if !n.is_some_and(|n| (1..=16).contains(&n)) {
                        return Err(limit.span.err("E_LENGTH", "expected 1 to 16 workers"));
                    }
                }
                return Ok(U64);
            }
            ("parallel", [count, name, args @ ..]) => {
                let n = count.atom().ok().and_then(int_literal);
                if n.is_some_and(|n| !(1..=64).contains(&n)) {
                    return Err(count.span.err("E_LENGTH", "expected 1 to 64 parts"));
                }
                self.typed(count, U64)?;
                self.parts(name, args)?;
            }
            ("app" | "windows" | "window", _) => self.windows(op, args, span)?,
            (
                "open_file" | "save_file" | "selection" | "refresh" | "sys_cpu" | "sys_ram"
                | "start_job" | "enable" | "show" | "show_hex" | "read_text" | "close",
                _,
            ) => return self.widget(op, args, span),
            (
                "aes_seal" | "aes_open" | "sha256" | "hmac_sha256" | "random_bytes" | "print_hex"
                | "wipe",
                _,
            ) => return self.crypto(op, args, span),
            ("ctz" | "clz" | "popcnt", [x]) => {
                if !self.scalar(x, None)?.integer() {
                    return Err(x.span.err("E_TYPE", "bit counts require an integer"));
                }
                return Ok(U64);
            }
            ("not", [x]) => return self.typed(x, Ty::Bool),
            ("neg" | "bitnot" | "-", [x]) => {
                let ty = self.scalar(x, expected)?;
                if !ty.integer() && (op == "bitnot" || !ty.float()) {
                    return Err(span.err("E_TYPE", "expected an integer"));
                }
                return Ok(ty);
            }
            ("abs" | "sqrt", [x]) => {
                let want = if op == "sqrt" {
                    root(expected)
                } else {
                    expected
                };
                let ty = self.scalar(x, want)?;
                if ty.float() || op == "abs" && matches!(ty, Ty::I(_)) {
                    return Ok(ty);
                }
                let text = if op == "sqrt" {
                    format!("sqrt takes f32 or f64, not {ty}")
                } else {
                    format!("abs takes a signed number, {ty} is never negative")
                };
                return Err(x.span.err("E_TYPE", text));
            }
            ("/" | "%" | "<<" | ">>", [a, b]) => return self.binary(op, a, b, expected),
            (_, [a, b]) if compares(op) => return self.binary(op, a, b, expected),
            (_, [a, b, rest @ ..])
                if matches!(op, "+" | "-" | "*" | "&" | "|" | "^" | "min" | "max")
                    || checked(op).is_some() =>
            {
                let mut ty = self.binary(op, a, b, expected)?;
                for x in rest {
                    ty = self.combine(op, ty, a.span, x)?;
                }
                return Ok(ty);
            }
            (_, [x]) if Ty::parse(op).is_some() => {
                let to = Ty::parse(op).unwrap();
                if to == Ty::Unit {
                    return Err(x.span.err("E_TYPE", "cannot cast to void"));
                }
                if matches!(
                    self.scalar(x, None)?,
                    Ty::Named(_) | Ty::Box(_) | Ty::Shared(_)
                ) {
                    return Err(x.span.err("E_TYPE", "cannot cast a named value"));
                }
                return Ok(to);
            }
            _ if CORE.contains(&op)
                || SOFT.contains(&op)
                || Ty::parse(op).is_some()
                || !op.as_bytes()[0].is_ascii_alphabetic() && !op.starts_with('_') =>
            {
                let text = format!("invalid form '{op}' with {}", arguments(args.len()));
                return Err(span.err("E_ARITY", text));
            }
            _ => return self.call(op, args, span),
        }
        Ok(Ty::Unit)
    }

    /// The type of what an assignment changes.
    fn place(&mut self, n: &'a Node<'a>, right: &Node) -> Result<(Ty, bool)> {
        if self.look(n)?.is_some() {
            let text = format!(
                "'{}' is read-only, a function needs a (box S) or (shared S) parameter to change it",
                origin(n)
            );
            return Err(n.span.err("E_READONLY", text));
        }
        match n.call() {
            Ok(("field", [object, key])) => {
                if let Some(t) = self.handle(object) {
                    // A right operand may replace a shared variable.
                    if matches!(t, Ty::Shared(_))
                        && rebinds(std::slice::from_ref(right), object.atom()?)
                    {
                        self.hold(t);
                    }
                    return Ok((self.field(t.object().unwrap(), key)?, true));
                }
                let (of, writable) = self.place(object, right)?;
                if let Some(inner) = of.object() {
                    // A call on the right can replace this field through an alias.
                    if matches!(right.form, Form::List(_)) {
                        self.hold(of);
                    }
                    return Ok((self.field(inner, key)?, true));
                }
                Ok((self.field(of, key)?, writable))
            }
            Ok(("get", [a, i])) => Ok((self.access(a, i, true)?, true)),
            Ok(_) => {
                let text = "only a var, an element or one of their fields can change";
                Err(n.span.err("E_MUT", text))
            }
            Err(_) => {
                let name = n.name()?;
                match self.lookup(name) {
                    Some(Local::Scalar(Ty::Box(_), _)) => Err(n
                        .span
                        .err("E_MUT", "change the fields of a box, its owner is fixed")),
                    Some(Local::Scalar(ty, mutable))
                        if mutable || !self.records.links(ty).is_empty() =>
                    {
                        Ok((ty, mutable))
                    }
                    Some(_) => Err(n.span.err("E_MUT", format!("'{name}' is not a var"))),
                    None => Err(n.span.err("E_NAME", format!("unknown binding '{name}'"))),
                }
            }
        }
    }

    /// The type of an element.
    fn access(&mut self, a: &'a Node<'a>, i: &'a Node<'a>, write: bool) -> Result<Ty> {
        let locked = self.locked.len();
        let b = self.elements(a, write)?;
        self.typed(i, U64)?;
        if !write {
            self.locked.truncate(locked);
        }
        if let (Some(v), Some(len)) = (i.atom().ok().and_then(int_literal), b.known)
            && v >= len as i128
        {
            let text = format!("index {v} outside length {len}");
            return Err(i.span.err("E_BOUNDS", text));
        }
        Ok(b.ty)
    }

    fn loop_body(&mut self, body: &'a [Node<'a>], span: Span) -> Result<()> {
        self.loops += 1;
        let found = self.sequence(body, Some(Ty::Unit))?;
        found.expect(Ty::Unit, span)?;
        self.loops -= 1;
        self.scopes.pop();
        Ok(())
    }

    /// Only modules can use what a module keeps to itself. Otherwise a program
    /// could call the system without the effect `native`.
    fn reach(&self, target: usize, span: Span) -> Result<()> {
        let f = &self.functions[target];
        match f.module {
            Some(m) if self.outside() && (f.native.is_some() || f.name.starts_with('_')) => {
                Err(span.err("E_FN", format!("'{}' is internal to {m}", f.name)))
            }
            _ => Ok(()),
        }
    }
    /// Whether the function belongs to the program, not to a module.
    fn outside(&self) -> bool {
        self.functions[self.index].module.is_none()
    }

    /// (parallel COUNT FN VIEW ARG ...) calls the function once for each part
    /// of the view, with the place of its first element as the last argument.
    fn parts(&mut self, name: &'a Node<'a>, args: &'a [Node<'a>]) -> Result<()> {
        let Some(&j) = self.symbols.get(name.name()?) else {
            return Err(name.span.err("E_FN", "unknown function for the parts"));
        };
        self.reach(j, name.span)?;
        let f = &self.functions[j];
        let fits = match f.params.as_slice() {
            [part, rest @ .., at] => {
                let read = |p: &Param| {
                    !self.records.managed(p.ty) && matches!(p.mode, Mode::Value | Mode::Read)
                };
                part.mode == Mode::Write
                    && rest.iter().all(read)
                    && (at.ty, at.mode) == (U64, Mode::Value)
            }
            _ => false,
        };
        if !fits || f.ret != Ty::Unit || f.native.is_some() {
            let text =
                "expected a function like (fn f ((part (rw T)) (x (ro T)) (at u64)) void ...)";
            return Err(name.span.err("E_TYPE", text));
        }
        self.pass(j, args, 1, name.span, Thread::Part)?;
        self.body.effects |= TASK;
        Ok(())
    }

    fn worker(&mut self, name: &Node, thread: Thread) -> Result<()> {
        let Some(&target) = self.symbols.get(name.name()?) else {
            return Err(name.span.err("E_FN", "unknown worker function"));
        };
        self.reach(target, name.span)?;
        let f = &self.functions[target];
        let one = matches!(f.params.as_slice(), [p] if p.ty == U64 && p.mode == Mode::Value);
        if f.ret != U64 || !one {
            let text = "expected a worker taking and returning u64";
            return Err(name.span.err("E_TYPE", text));
        }
        self.body.calls.push(Call {
            target,
            span: name.span,
            stdin_borrowed: false,
            in_window: self.window.is_some(),
            thread,
            repeated: true,
        });
        if thread == Thread::Worker {
            self.body.uses |= THREADS | SYSTEM;
        }
        self.body.effects |= TASK;
        Ok(())
    }

    fn call(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Ty> {
        let Some(&j) = self.symbols.get(op) else {
            let add = crate::modules::offers(op)
                .map(|m| format!(", add (import \"{m}\")"))
                .unwrap_or_default();
            return Err(span.err("E_FN", format!("unknown function '{op}'{add}")));
        };
        self.reach(j, span)?;
        if op == "main" {
            return Err(span.err("E_MAIN", "main cannot be called"));
        }
        self.pass(j, args, 0, span, Thread::Same)
    }

    /// Check the arguments of a call. The compiler adds some at the end.
    fn pass(
        &mut self,
        j: usize,
        args: &'a [Node<'a>],
        added: usize,
        span: Span,
        thread: Thread,
    ) -> Result<Ty> {
        let f = &self.functions[j];
        let expected = f.params.len() - added;
        if args.len() != expected {
            let (name, n) = (f.name, arguments(expected));
            let text = format!("'{name}' expects {n}, got {}", args.len());
            return Err(span.err("E_ARITY", text));
        }
        let mut loans: Vec<(Origin, Mode)> = Vec::new();
        let mut binds = Binds::new();
        // A bare number takes the type that the other arguments decide.
        let bare = |i: &usize| {
            matches!(f.params[*i].ty, Ty::Any(_))
                && matches!(args[*i].form, Form::Atom(s) if is_literal(s))
        };
        let order = (0..args.len()).filter(|i| !bare(i));
        for i in order.chain((0..args.len()).filter(bare)) {
            let (p, a) = (&f.params[i], &args[i]);
            if self.constant(f, i, a)? {
                continue;
            }
            let ty = resolve(p.ty, &binds);
            let open = matches!(ty, Ty::Any(_));
            let look = p.mode == Mode::Look;
            if look || p.mode == Mode::Value && ty.object().is_some() {
                // A reader does not care who owns the object.
                let fits = |t: Ty| match look && t.object() == ty.object() {
                    true => Ok(()),
                    false => t.expect(ty, a.span),
                };
                if let Some(t) = self.look(a)? {
                    self.enter(a)?;
                    fits(self.part(t, !look, a)?)?;
                    if a.list().is_ok() {
                        self.hold(t);
                    }
                } else if let Some(t) = self.handle(a) {
                    fits(t)?;
                    let name = a.atom()?;
                    let writes = |q: &Param| q.mode != Mode::Look;
                    let taken = |(x, q): (&Node, &Param)| x.is(name) && (writes(q) || writes(p));
                    if matches!(t, Ty::Box(_)) && args[..i].iter().zip(&f.params).any(taken) {
                        let text = "a box can be borrowed only once per call, unless every borrow is (ro (box S))";
                        return Err(a.span.err("E_ALIAS", text));
                    }
                    if matches!(t, Ty::Shared(_)) && rebinds(&args[i + 1..], name) {
                        self.hold(t);
                    }
                } else {
                    let t = self.scalar(a, (!look).then_some(ty))?;
                    fits(t)?;
                    if matches!(t, Ty::Shared(_)) && !self.allocated(a) {
                        self.hold(t);
                    }
                }
                continue;
            }
            let found = if p.mode == Mode::Value {
                self.scalar(a, (!open).then_some(ty))?
            } else {
                let (root, found) = match p.mode {
                    Mode::Dict if self.valued(a).is_ok() => {
                        return Err(a.span.err("E_TYPE", "expected a dict without values"));
                    }
                    Mode::Dict => (self.table(a)?, ty),
                    Mode::Map => self.valued(a)?,
                    Mode::List => self.listed(a)?,
                    Mode::Items => self.owned_list(a).ok_or_else(|| {
                        a.span
                            .err("E_TYPE", "expected the name of a list with shared objects")
                    })?,
                    _ => {
                        let b = self.buffer(a, p.mode == Mode::Write)?;
                        (b.root, b.ty)
                    }
                };
                let reads = |m: Mode| matches!(m, Mode::Read | Mode::Items);
                let shared = |l: &(Origin, Mode)| l.0 == root && !(reads(l.1) && reads(p.mode));
                if loans.iter().any(shared) {
                    return Err(a.span.err(
                        "E_ALIAS",
                        "a writable buffer must be the only reference to that buffer in a call",
                    ));
                }
                loans.push((root, p.mode));
                found
            };
            if p.mode == Mode::Value
                && !self.records.links(found).is_empty()
                && !self.fixed_binding(a)
            {
                self.hold(found);
            }
            if let Ty::Any(c) = ty {
                if self.records.managed(found) {
                    return Err(a.span.err(
                        "E_TYPE",
                        "declare the type of an object or a value with shared fields explicitly",
                    ));
                }
                let at = binds.partition_point(|b| b.0 < c);
                binds.insert(at, (c, found));
            } else {
                found.expect(ty, a.span)?;
            }
        }
        let ret = resolve(f.ret, &binds);
        self.hold(ret);
        let target = if binds.is_empty() {
            j
        } else {
            self.instance((j, binds))
        };
        self.body.calls.push(Call {
            target,
            span,
            stdin_borrowed: !matches!(self.input, Input::Free),
            in_window: self.window.is_some(),
            repeated: self.loops != 0 || thread != Thread::Same,
            thread,
        });
        Ok(ret)
    }

    /// Whether an argument of a library function is `null` or a literal that
    /// the compiler ends with a zero.
    fn constant(&self, f: &Function, i: usize, a: &Node) -> Result<bool> {
        let Some(native) = &f.native else {
            return Ok(false);
        };
        let text = native.args.contains(&Pass::Text(i));
        match &a.form {
            Form::Atom("null") if f.params[i].mode != Mode::Value => {
                Ok(self.lookup("null").is_none())
            }
            Form::Text(s) if text && s.contains('\0') => {
                Err(a.span.err("E_TYPE", "a zero would end this text too early"))
            }
            Form::Text(_) => Ok(text),
            _ => Ok(false),
        }
    }

    /// The place of an instance, which may be a new one behind all functions.
    fn instance(&mut self, key: (usize, Binds)) -> usize {
        if let Some(j) = self.instances.get(&key) {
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
    ) -> Result<Ty> {
        let want = operand(
            a,
            b,
            expected.filter(|_| !compares(op)),
            |op| self.own(op),
            |name| match self.lookup(name) {
                Some(Local::Scalar(ty, _) | Local::List(_, ty) | Local::Dict(_, Some(ty))) => {
                    Some(ty)
                }
                Some(Local::Buf(b)) => Some(b.ty),
                _ => None,
            },
        );
        let ty = self.scalar(a, want)?;
        self.combine(op, ty, a.span, b)
    }

    fn combine(&mut self, op: &str, ty: Ty, left: Span, b: &'a Node<'a>) -> Result<Ty> {
        self.typed(b, ty)?;
        let equality = matches!(op, "==" | "!=");
        match ty {
            Ty::Box(_) | Ty::Shared(_) => {
                return Err(left.err("E_TYPE", "use a field or unbox to read an object"));
            }
            Ty::Named(_)
                if !(equality && matches!(self.records.shape(ty), Some(Shape::Enum(_)))) =>
            {
                return Err(left.err("E_TYPE", "only enum equality supports named values"));
            }
            Ty::Bool if equality => {}
            Ty::F(_)
                if checked(op).is_none() && !matches!(op, "%" | "&" | "|" | "^" | "<<" | ">>") => {}
            Ty::Bool | Ty::F(_) => {
                return Err(left.err("E_TYPE", format!("'{op}' is not defined for {ty}")));
            }
            _ => {}
        }
        Ok(if compares(op) { Ty::Bool } else { ty })
    }
}

fn compares(op: &str) -> bool {
    matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">=")
}

fn arguments(n: usize) -> String {
    format!("{n} argument{}", if n == 1 { "" } else { "s" })
}
