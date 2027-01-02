//! Types and code for the plain surface. Every name, element and parameter
//! has a cell that only moves up a small lattice. The whole program is built
//! again until no cell moves, and that last build is the result.
//!
//! An int is 64 bits wide and traps instead of wrapping, so a program prints
//! what Python prints or stops. Objects live in one growing area that is
//! released at the end.
use super::*;
use crate::syntax::{Error, Result, Span};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

mod bytes;
mod calls;
mod format;
mod iters;
mod loops;
mod mix;
mod regex;
mod tables;
mod values;

type Cell = u32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum T {
    /// Not known yet, or never.
    Any,
    None,
    Bool,
    Int,
    /// An integer from u64, or a literal above the signed range.
    Nat,
    /// An integer of 128 bits, the low half first.
    Wide,
    Float,
    Str,
    Bytes,
    List(Cell),
    Set(Cell),
    /// Keys, values, and what a missing key does: 0 fails, 1 gets an empty
    /// value, 2 counts as zero, and from 3 on gets the zero of a scalar.
    Dict(Cell, Cell, u8),
    Tuple(u32),
    /// A tuple of any length, kept like a list.
    Row(Cell),
    /// A list literal of values that have no common type. It lives in memory
    /// like a list, and only constants index it, so each part has its own type.
    Fixed(u32),
    /// A match of the pattern with this number: its positions and the text.
    Found(u32),
    Opt(Cell),
    /// One of several scalars, as the kinds of mix.rs.
    Mix(u8),
}

#[derive(Clone, Debug)]
struct Value {
    t: T,
    p: Vec<Src>,
}
impl Value {
    fn new(t: T, p: &[Src]) -> Self {
        Self { t, p: p.to_vec() }
    }
    fn none() -> Self {
        Self::new(T::None, &[])
    }
}

/// Some parts of a value. Its type can have grown since it was built, and then
/// another pass follows.
fn cut(v: &Value, from: usize, n: usize) -> Vec<Src> {
    let part = |i| v.p.get(i).copied().unwrap_or(Src::K(0));
    (from..from + n).map(part).collect()
}

/// Words at the start of storage. The first one belongs to growing memory.
mod at {
    pub const HEAP: u64 = 0;
    pub const TOP: u64 = 8;
    /// Kind, text address and length of an exception on its way.
    pub const ERROR: u64 = 16;
    pub const MESSAGE: u64 = 24;
    /// The trap text for an exception that nobody handles.
    pub const TRAP: u64 = 40;
    // The prelude keeps the input buffer, its end and the position in it at 56
    // to 72, and from 80 the texts that can still grow in place.
    /// The status of a sys.exit that a handler can still see.
    pub const STATUS: u64 = 80 + 8 + 8 * 24;
    pub const FREE: u32 = STATUS as u32 + 8;
}
const CHUNK: u64 = 1 << 16;

/// Exceptions and the more general kind of each.
const KINDS: &[(&str, &str)] = &[
    ("", ""),
    ("BaseException", ""),
    ("Exception", "BaseException"),
    ("ValueError", "Exception"),
    ("ArithmeticError", "Exception"),
    ("ZeroDivisionError", "ArithmeticError"),
    ("LookupError", "Exception"),
    ("IndexError", "LookupError"),
    ("KeyError", "LookupError"),
    ("TypeError", "Exception"),
    ("AssertionError", "Exception"),
    ("RuntimeError", "Exception"),
    ("NotImplementedError", "RuntimeError"),
    ("EOFError", "Exception"),
    ("StopIteration", "Exception"),
    ("SystemExit", "BaseException"),
    ("SyntaxError", "Exception"),
    ("OverflowError", "ArithmeticError"),
    ("OSError", "Exception"),
    ("UnicodeDecodeError", "ValueError"),
    ("AttributeError", "Exception"),
    ("NameError", "Exception"),
];

static PRELUDE: &str = concat!(
    include_str!("plain/prelude.larp"),
    include_str!("plain/maths.larp")
);

/// A function of the library. Reading all of them takes longer than compiling
/// a small program, so each is read when something first calls it.
struct Shelved {
    text: &'static str,
    nodes: OnceCell<Vec<Node<'static>>>,
}
impl Shelved {
    fn all(library: &'static str) -> HashMap<&'static str, Self> {
        let starts: Vec<_> = library.match_indices("\ndef ").map(|m| m.0 + 1).collect();
        let ends = starts.iter().skip(1).copied().chain([library.len()]);
        (starts.iter().zip(ends))
            .map(|(&start, end)| {
                let text = &library[start..end];
                let name = &text[4..text.find('(').unwrap()];
                let nodes = OnceCell::new();
                (name, Self { text, nodes })
            })
            .collect()
    }
    fn node(&self) -> &Node<'static> {
        let read = || crate::plain::parse(self.text).expect("the library reads");
        &self.nodes.get_or_init(read)[0]
    }
}

/// A function, with the script itself as the first one.
struct Inst<'a> {
    name: &'a str,
    params: &'a [Node<'a>],
    body: &'a [Node<'a>],
    ret_type: Option<&'a Node<'a>>,
    parent: Option<usize>,
    /// Names that it assigns, and those among them that others read.
    own: BTreeSet<&'a str>,
    shared: BTreeSet<&'a str>,
    /// Exact types, for an instance of a library function.
    exact: Vec<T>,
    library: bool,
    cached: bool,
    ret: Cell,
    /// Its place in the module during the current pass.
    place: Option<u32>,
}

struct Var {
    cell: Cell,
    regs: Vec<Reg>,
    /// Offset in storage of a shared variable, behind its flag.
    home: Option<u32>,
    flag: Option<Reg>,
}

/// What is certain at a place: which variables have a value, and which of
/// their versions holds it. A name gets another version with each new type.
#[derive(Clone, Default)]
struct State {
    set: BTreeSet<usize>,
    now: BTreeMap<Cell, u32>,
}
const MIXED: u32 = u32::MAX;
impl State {
    fn insert(&mut self, v: usize) {
        self.set.insert(v);
    }
    fn version(&self, c: Cell) -> u32 {
        self.now.get(&c).copied().unwrap_or(0)
    }
    /// What two paths have in common.
    fn meet(&self, other: &Self) -> Self {
        let mut now = BTreeMap::new();
        for c in self.now.keys().chain(other.now.keys()) {
            let (a, b) = (self.version(*c), other.version(*c));
            now.insert(*c, if a == b { a } else { MIXED });
        }
        let set = &self.set & &other.set;
        Self { set, now }
    }
}

struct Cold {
    label: u32,
    kind: usize,
    message: &'static str,
    trap: u32,
    to: u32,
}

struct Plain<'a> {
    b: Builder<'a>,
    cells: Vec<(Cell, T)>,
    tuples: Vec<Vec<Cell>>,
    named: HashMap<(usize, usize, &'a str), Cell>,
    /// The lists that are deques.
    queues: BTreeSet<Cell>,
    /// The lists that are bytearrays.
    arrays: BTreeSet<Cell>,
    /// Whether a cell of integers got one that may need more than a byte.
    large: Vec<bool>,
    groups: HashMap<(usize, usize), u32>,
    insts: Vec<Inst<'a>>,
    functions: HashMap<(usize, &'a str), usize>,
    library: &'a HashMap<&'static str, Shelved>,
    instances: HashMap<String, usize>,
    kinds: Vec<(&'a str, &'a str)>,
    /// What earlier passes found, which also must come to rest.
    flagged: BTreeSet<(usize, &'a str)>,
    /// Variables of outer functions that have a value at every call of a
    /// function, by the function that owns them.
    given: HashMap<usize, BTreeSet<(usize, &'a str)>>,
    /// Variables that need one type for all versions.
    loose: BTreeSet<Cell>,
    /// Assignments that start another version of a variable.
    split: HashMap<(usize, u32), u32>,
    /// Variables that come around a loop with another version.
    turned: BTreeSet<(usize, usize, Cell)>,
    caught: BTreeSet<usize>,
    /// Library functions that can raise, for values of a wrong type.
    throws: BTreeSet<usize>,
    calls: BTreeSet<(usize, usize)>,
    group: Vec<u32>,
    changed: bool,
    /// Names for functions and streams of modules.
    aliases: HashMap<(usize, &'a str), String>,
    /// Names that definitions and imports of the script bind, those bound so
    /// far, and those that a use can come before, with a flag in storage.
    binders: BTreeSet<&'a str>,
    bound: BTreeSet<&'a str>,
    late: BTreeSet<&'a str>,
    flags: HashMap<&'a str, u32>,
    /// The cell of hashes and positions.
    int_cell: Cell,
    errors: Vec<Error>,
    fatal: Option<Error>,

    // The current pass and function.
    queue: Vec<usize>,
    made: Vec<(u32, Func)>,
    places: u32,
    homes: HashMap<(usize, &'a str), u32>,
    /// Storage for defaults and for results of cached functions.
    defaults: HashMap<usize, u32>,
    storage: u32,
    scratch: (u32, usize),
    new_calls: BTreeSet<(usize, usize)>,
    me: usize,
    vars: Vec<Var>,
    versions: HashMap<(usize, u32), usize>,
    scopes: Vec<HashMap<&'a str, usize>>,
    known: State,
    /// Every assignment so far, as the variable and its version.
    wrote: Vec<(Cell, u32)>,
    loops: Vec<(u32, u32)>,
    handlers: Vec<u32>,
    /// Loops and handlers that a finally clause encloses.
    fences: Vec<usize>,
    active: Vec<[Src; 3]>,
    cold: Vec<Cold>,
    out: u32,
    /// Where an exception goes that nobody handles.
    lost: Option<u32>,
    /// The arguments of the running call of a cached function.
    memo: Option<Value>,
    /// What an inner call would overwrite, and its content before.
    saved: Vec<(u32, Vec<Reg>)>,
    /// Registers with the address of a literal of one byte.
    singles: HashMap<Reg, u8>,
    level: Option<Reg>,
    reads: bool,
    /// Arithmetic keeps results above 64 bits, as the program compares with
    /// numbers that only fit there.
    wide: bool,
    /// Whether a sys.exit can meet a handler.
    leaves: bool,
    /// Names with one assignment, of a known integer.
    fixed: HashMap<&'a str, i128>,
    /// List literals, by their nodes, whose values have no common type.
    unlike: BTreeSet<usize>,
    /// Regular expressions, by the nodes of their texts.
    patterns: Vec<(usize, regex::Regex)>,
    round: usize,
}

/// Check and build a program. The entry function comes first.
pub fn compile(nodes: &[Node]) -> Result<Module> {
    let library = Shelved::all(PRELUDE);
    let mut unlike = BTreeSet::new();
    loop {
        let before = unlike.len();
        let r = infer(nodes, &library, &mut unlike);
        // All types are found anew when a literal turned out to be no list.
        if unlike.len() == before {
            return r;
        }
    }
}
fn infer(
    nodes: &[Node],
    library: &HashMap<&'static str, Shelved>,
    unlike: &mut BTreeSet<usize>,
) -> Result<Module> {
    let (symbols, records) = (HashMap::default(), Records::default());
    let picks = Picks::default();
    let mut p = Plain {
        b: Builder::bare(&symbols, &picks, &records),
        cells: Vec::new(),
        tuples: Vec::new(),
        named: HashMap::default(),
        queues: BTreeSet::default(),
        arrays: BTreeSet::default(),
        large: Vec::new(),
        groups: HashMap::default(),
        insts: Vec::new(),
        functions: HashMap::default(),
        library,
        instances: HashMap::default(),
        kinds: KINDS.to_vec(),
        flagged: BTreeSet::new(),
        given: HashMap::default(),
        loose: BTreeSet::new(),
        split: HashMap::default(),
        turned: BTreeSet::new(),
        caught: BTreeSet::new(),
        throws: BTreeSet::new(),
        calls: BTreeSet::new(),
        group: Vec::new(),
        changed: false,
        aliases: HashMap::default(),
        binders: BTreeSet::new(),
        bound: BTreeSet::new(),
        late: BTreeSet::new(),
        flags: HashMap::default(),
        int_cell: 0,
        errors: Vec::new(),
        fatal: None,
        queue: Vec::new(),
        made: Vec::new(),
        places: 0,
        homes: HashMap::default(),
        defaults: HashMap::default(),
        storage: 0,
        scratch: (0, 0),
        new_calls: BTreeSet::new(),
        me: 0,
        vars: Vec::new(),
        versions: HashMap::default(),
        scopes: Vec::new(),
        known: State::default(),
        wrote: Vec::new(),
        loops: Vec::new(),
        handlers: Vec::new(),
        fences: Vec::new(),
        active: Vec::new(),
        cold: Vec::new(),
        out: 0,
        lost: None,
        memo: None,
        saved: Vec::new(),
        singles: HashMap::default(),
        level: None,
        reads: false,
        wide: false,
        leaves: false,
        fixed: HashMap::default(),
        unlike: unlike.clone(),
        patterns: Vec::new(),
        round: 0,
    };
    let known = p.unlike.len();
    p.int_cell = p.cell(T::Int);
    p.declare("main", &[], nodes, None, None);
    p.share();
    binders(nodes, &mut p.binders);
    p.fix(nodes);
    for round in 0..200 {
        p.round = round;
        let done = p.pass();
        if p.unlike.len() > known {
            *unlike = std::mem::take(&mut p.unlike);
            return Ok(Module::default());
        }
        done?;
        if !p.changed {
            let mut errors = std::mem::take(&mut p.errors).into_iter();
            if let Some(mut first) = errors.next() {
                first.more = errors.take(9).map(|e| *e).collect();
                return Err(first);
            }
            return Ok(p.b.m);
        }
    }
    Err(Span::default().err("E_TYPE", "the types of this program do not settle"))
}

impl<'a> Builder<'a> {
    fn bare(symbols: &'a HashMap<&'a str, usize>, picks: &'a Picks, records: &'a Records) -> Self {
        Self {
            outlined: Vec::new(),
            functions: &[],
            symbols,
            records,
            m: Module::default(),
            params: Vec::new(),
            depth: Vec::new(),
            pools: Vec::new(),
            groups: Vec::new(),
            frame: None,
            framed: false,
            frames: Vec::new(),
            level: Src::K(0),
            ops: Vec::new(),
            labels: Vec::new(),
            scopes: Vec::new(),
            loops: Vec::new(),
            active: 0,
            peak: 0,
            once: false,
            index: 0,
            picks,
            panel: None,
            native: false,
            heap: Heap::default(),
            sizes: Vec::new(),
            held: Vec::new(),
        }
    }
}

fn target_names<'a>(n: &'a Node<'a>, own: &mut BTreeSet<&'a str>) {
    match &n.form {
        Form::Atom(s) => {
            own.insert(s);
        }
        Form::List(v)
            if v.first()
                .is_some_and(|h| h.is("tuple") || h.is("list") || h.is("*")) =>
        {
            v[1..].iter().for_each(|n| target_names(n, own));
        }
        _ => {}
    }
}

/// The names that a body assigns outside of nested functions.
fn assigned<'a>(nodes: &'a [Node<'a>], own: &mut BTreeSet<&'a str>, free: &mut BTreeSet<&'a str>) {
    fn walrus<'a>(n: &'a Node<'a>, own: &mut BTreeSet<&'a str>) {
        let Form::List(v) = &n.form else { return };
        if v.first().is_some_and(|h| h.is("walrus")) {
            target_names(&v[1], own);
        }
        v.iter().for_each(|n| walrus(n, own));
    }
    for n in nodes {
        let Ok((op, args)) = n.call() else { continue };
        match op {
            "=" => args[..args.len() - 1]
                .iter()
                .for_each(|n| target_names(n, own)),
            "typed" => target_names(&args[0], own),
            "update" => target_names(&args[1], own),
            "for" => target_names(&args[0], own),
            "except" => {
                if !args[1].is("_") {
                    target_names(&args[1], own);
                }
            }
            "global" | "nonlocal" => free.extend(args.iter().filter_map(|n| n.atom().ok())),
            _ => {}
        }
        match op {
            "def" | "decorate" | "class" | "lambda" => {}
            "do" | "if" | "while" | "for" | "try" | "except" | "else" | "finally" => {
                args.iter().for_each(|n| walrus(n, own));
                assigned(args, own, free);
            }
            _ => walrus(n, own),
        }
    }
}

/// Every name that the program binds, once for each place.
fn bindings<'a>(n: &'a Node<'a>, out: &mut Vec<&'a str>, known: &mut Vec<(&'a str, &'a Node<'a>)>) {
    let Form::List(items) = &n.form else { return };
    if let Ok((op, args)) = n.call() {
        let mut own = BTreeSet::new();
        match (op, args) {
            ("=", [all @ .., v]) => {
                all.iter().for_each(|n| target_names(n, &mut own));
                if let ([name], Form::Atom(_) | Form::List(_)) = (all, &v.form)
                    && let Ok(name) = name.atom()
                {
                    known.push((name, v));
                }
            }
            ("typed" | "for" | "walrus", [x, ..]) | ("update" | "except", [_, x, ..]) => {
                target_names(x, &mut own);
            }
            ("def", [name, params, ..]) => {
                target_names(name, &mut own);
                for p in params.list().unwrap_or_default() {
                    target_names(p.list().map_or(p, |p| &p[0]), &mut own);
                }
            }
            ("lambda", [params, ..]) => {
                for p in params.list().unwrap_or_default() {
                    target_names(p.list().map_or(p, |p| &p[0]), &mut own);
                }
            }
            _ => {}
        }
        out.extend(own);
    }
    items.iter().for_each(|n| bindings(n, out, known));
}

/// Names that a form uses, without nested functions.
fn atoms<'a>(n: &'a Node<'a>, out: &mut BTreeSet<&'a str>) {
    match &n.form {
        Form::Atom(s) => {
            out.insert(s);
        }
        Form::List(v) => {
            let skip = match v.first() {
                Some(h) if h.is("def") => return,
                Some(h) if h.is(".") => 2,
                Some(h) if h.is("named") => 1,
                _ => 0,
            };
            for (i, n) in v.iter().enumerate() {
                if i == 0 || i != skip {
                    atoms(n, out);
                }
            }
        }
        Form::Text(_) => {}
    }
}
/// Names that functions and imports of the script itself bind.
fn binders<'a>(nodes: &'a [Node<'a>], out: &mut BTreeSet<&'a str>) {
    for n in nodes {
        match n.call() {
            Ok(("def", [name, ..])) => out.extend(name.atom()),
            Ok((op @ ("import" | "from"), [text])) => out.extend(imported(op, text)),
            Ok(("decorate" | "do" | "if" | "try" | "except" | "else" | "finally", args)) => {
                binders(args, out);
            }
            _ => {}
        }
    }
}
fn imported<'a>(op: &str, text: &'a Node<'a>) -> Vec<&'a str> {
    let text = text.atom().unwrap_or("");
    let names = match op {
        "from" => text.split_once(" import").map_or("", |t| t.1),
        _ => text,
    };
    let names = names.trim_matches(|c: char| c.is_whitespace() || "()".contains(c));
    let last = |s: &'a str| s.split_whitespace().last();
    names.split(',').filter_map(last).collect()
}

impl<'a> Plain<'a> {
    /// Find the names that stand for one known integer.
    fn fix(&mut self, nodes: &'a [Node<'a>]) {
        let (mut all, mut known) = (Vec::new(), Vec::new());
        nodes.iter().for_each(|n| bindings(n, &mut all, &mut known));
        known.retain(|(name, _)| all.iter().filter(|s| *s == name).count() == 1);
        for _ in 0..2 {
            for (name, v) in &known {
                if let Some(v) = self.constant(v) {
                    self.fixed.insert(name, v);
                }
            }
        }
    }
    // Functions and their variables, before any types.
    fn declare(
        &mut self,
        name: &'a str,
        params: &'a [Node<'a>],
        body: &'a [Node<'a>],
        ret_type: Option<&'a Node<'a>>,
        parent: Option<usize>,
    ) -> usize {
        let (mut own, mut free) = (BTreeSet::new(), BTreeSet::new());
        assigned(body, &mut own, &mut free);
        own.retain(|s| !free.contains(s));
        for p in params {
            if let Ok([name, ..]) = p.list() {
                own.extend(name.atom().ok());
            }
        }
        let ret = self.cell(T::Any);
        self.insts.push(Inst {
            name,
            params,
            body,
            ret_type,
            parent,
            own,
            shared: BTreeSet::new(),
            exact: Vec::new(),
            library: false,
            cached: false,
            ret,
            place: None,
        });
        let me = self.insts.len() - 1;
        self.nested(body, me);
        me
    }
    fn nested(&mut self, nodes: &'a [Node<'a>], me: usize) {
        for n in nodes {
            let Ok((op, args)) = n.call() else { continue };
            match (op, args) {
                ("def", [name, params, ret, body]) => {
                    let Ok(id) = name.atom() else { continue };
                    let body = &body.list().unwrap()[1..];
                    let params = params.list().unwrap();
                    let ret = (!ret.is("_")).then_some(ret);
                    let f = self.declare(id, params, body, ret, Some(me));
                    self.functions.insert((me, id), f);
                }
                ("decorate", [what, def]) => {
                    self.nested(std::slice::from_ref(def), me);
                    let mut what = what;
                    if let Ok(("call", [f, ..])) = what.call() {
                        what = f;
                    }
                    if let Ok((".", [_, name])) = what.call() {
                        what = name;
                    }
                    let cached = what.is("cache") || what.is("lru_cache");
                    let name = def.call().ok().and_then(|(_, args)| args[0].atom().ok());
                    if let Some(f) = name.and_then(|name| self.functions.get(&(me, name)))
                        && cached
                    {
                        self.insts[*f].cached = true;
                    }
                }
                ("class", [name, rest @ ..]) => {
                    let base = match rest {
                        [base, _] => base.list().ok().and_then(|b| b.get(1)?.atom().ok()),
                        _ => None,
                    };
                    if let (Ok(name), Some(base)) = (name.atom(), base) {
                        self.kinds.push((name, base));
                    }
                }
                ("do" | "if" | "while" | "for" | "try" | "except" | "else" | "finally", args) => {
                    self.nested(args, me);
                }
                _ => {}
            }
        }
    }
    /// Find the variables that nested functions read or assign.
    fn share(&mut self) {
        for i in 1..self.insts.len() {
            let mut used = BTreeSet::new();
            self.insts[i].body.iter().for_each(|n| atoms(n, &mut used));
            for name in used {
                let mut f = Some(i);
                while let Some(k) = f
                    && !self.insts[k].own.contains(name)
                {
                    f = self.insts[k].parent;
                }
                if let Some(k) = f.filter(|k| *k != i) {
                    self.insts[k].shared.insert(name);
                }
            }
        }
    }

    fn flag_of(&mut self, name: &'a str) -> Src {
        let at = *self.flags.entry(name).or_insert_with(|| {
            self.storage += 8;
            self.storage - 8
        });
        self.word(at.into())
    }
    /// The script has come to a definition or an import.
    fn bind(&mut self, name: &'a str) {
        if self.me == 0 && self.bound.insert(name) && self.late.contains(name) {
            let at = self.flag_of(name);
            self.store_word(at, 0, Src::K(1));
        }
    }
    /// Stop if the script uses a function or a module before it binds it.
    fn ready(&mut self, f: &'a Node<'a>) {
        let mut base = f;
        while let Ok((".", [m, _])) = base.call() {
            base = m;
        }
        let Ok(name) = base.atom() else { return };
        if self.me == 0 && self.bound.len() < self.binders.len() {
            // Everything that the call can reach counts.
            let (mut all, mut todo) = (BTreeSet::from([name]), vec![name]);
            while let Some(s) = todo.pop() {
                for f in self.insts.iter().filter(|f| f.name == s && !f.library) {
                    let mut used = BTreeSet::new();
                    f.body.iter().for_each(|n| atoms(n, &mut used));
                    todo.extend(used.into_iter().filter(|s| all.insert(s)));
                }
            }
            for s in all {
                if self.binders.contains(s) && !self.bound.contains(s) && self.late.insert(s) {
                    self.changed = true;
                }
            }
        }
        if self.late.contains(name) && !self.library_code() {
            let at = self.flag_of(name);
            let set = self.b.load(U64, at, Src::K(0));
            self.check(Bin::Ne, U64, set, Src::K(0), "R_UNSET", f.span);
        }
    }

    fn pass(&mut self) -> Result<()> {
        self.b.m = Module::default();
        self.b.m.objects = true;
        self.b.m.areas.push(Area {
            start: 0,
            frame: 0,
            shift: 40,
            count: 1,
        });
        self.changed = false;
        // The input buffer comes first, at a place that is known.
        let first = if self.reads {
            4096 + CHUNK as u32
        } else {
            at::FREE
        };
        (self.places, self.storage) = (0, first);
        self.scratch = (0, 0);
        self.homes.clear();
        self.bound.clear();
        self.flags.clear();
        self.defaults.clear();
        self.singles.clear();
        self.errors.clear();
        self.new_calls.clear();
        self.made.clear();
        self.group.resize(self.insts.len(), 0);
        for f in &mut self.insts {
            f.place = None;
        }
        self.reach(0);
        while let Some(i) = self.queue.pop() {
            self.function(i)?;
            if let Some(e) = self.fatal.take() {
                return Err(e);
            }
        }
        let calls = std::mem::take(&mut self.new_calls);
        if calls != self.calls {
            self.calls = calls;
            self.changed = true;
        }
        self.group = self.cycles();
        self.made.sort_by_key(|f| f.0);
        let made = std::mem::take(&mut self.made);
        self.b.m.funcs = made.into_iter().map(|f| f.1).collect();
        self.b.m.storage = self.storage.next_multiple_of(16);
        self.b.m.entry = 0;
        Ok(())
    }
    /// Number the groups of functions that can call each other.
    fn cycles(&self) -> Vec<u32> {
        let n = self.insts.len();
        let mut reach = vec![BTreeSet::new(); n];
        for (i, reach) in reach.iter_mut().enumerate() {
            let mut todo = vec![i];
            while let Some(k) = todo.pop() {
                for (_, to) in self.calls.range((k, 0)..(k + 1, 0)) {
                    if reach.insert(*to) {
                        todo.push(*to);
                    }
                }
            }
        }
        (0..n)
            .map(|i| {
                let mut same = reach[i].iter().filter(|k| reach[**k].contains(&i));
                same.next().map_or(0, |k| *k as u32 + 1)
            })
            .collect()
    }
    fn reach(&mut self, i: usize) -> u32 {
        *self.insts[i].place.get_or_insert_with(|| {
            self.queue.push(i);
            self.places += 1;
            self.places - 1
        })
    }

    // Cells.
    fn cell(&mut self, t: T) -> Cell {
        let c = self.cells.len() as Cell;
        self.cells.push((c, t));
        self.large.push(t == T::Int);
        c
    }
    fn root(&self, mut c: Cell) -> Cell {
        while self.cells[c as usize].0 != c {
            c = self.cells[c as usize].0;
        }
        c
    }
    fn of(&self, c: Cell) -> T {
        self.cells[self.root(c) as usize].1
    }
    /// Whether a list is a deque. Only its text and its name show that.
    fn queue(&self, c: Cell) -> bool {
        let c = self.root(c);
        self.queues.iter().any(|q| self.root(*q) == c)
    }
    fn array(&self, c: Cell) -> bool {
        let c = self.root(c);
        self.arrays.iter().any(|q| self.root(*q) == c)
    }
    /// Whether the elements of a list take one byte each.
    fn thin(&self, c: Cell) -> bool {
        match self.of(c) {
            T::Bool => true,
            T::Int => !self.large[self.root(c) as usize] || self.array(c),
            _ => false,
        }
    }
    /// Give integers in a list all their bits.
    fn thicken(&mut self, c: Cell) {
        let c = self.root(c) as usize;
        if self.cells[c].1 == T::Int && !self.large[c] {
            self.large[c] = true;
            self.changed = true;
        }
    }
    /// The cell that belongs to a place in the source, inside one function.
    fn cell_at(&mut self, n: &Node<'a>, name: &'a str) -> Cell {
        let key = (self.me, std::ptr::from_ref(n) as usize, name);
        if let Some(c) = self.named.get(&key) {
            return *c;
        }
        let c = self.cell(T::Any);
        self.named.insert(key, c);
        c
    }
    fn tuple_at(&mut self, n: &Node<'a>, types: &[T]) -> T {
        let key = (self.me, std::ptr::from_ref(n) as usize);
        let id = match self.groups.get(&key) {
            Some(id) if self.tuples[*id as usize].len() == types.len() => *id,
            _ => {
                let cells = types.iter().map(|_| self.cell(T::Any)).collect();
                self.tuples.push(cells);
                let id = self.tuples.len() as u32 - 1;
                self.groups.insert(key, id);
                id
            }
        };
        for (i, t) in types.iter().enumerate() {
            let c = self.tuples[id as usize][i];
            self.join(c, *t);
        }
        T::Tuple(id)
    }
    fn put_cell(&mut self, c: Cell, t: T) {
        let c = self.root(c) as usize;
        if self.cells[c].1 != t {
            self.cells[c].1 = t;
            self.changed = true;
        }
    }
    fn unify(&mut self, a: Cell, b: Cell) -> bool {
        let (a, b) = (self.root(a), self.root(b));
        if a == b {
            return true;
        }
        let t = self.cells[b as usize].1;
        self.cells[b as usize].0 = a;
        self.changed = true;
        let large = self.large[b as usize];
        self.large[a as usize] |= large;
        self.join_small(a, t)
    }
    /// Move a cell up so that it also holds `t`. False when nothing does.
    fn join(&mut self, c: Cell, t: T) -> bool {
        let fits = self.join_small(c, t);
        if t == T::Int {
            self.thicken(c);
        }
        fits
    }
    /// The same for what fits into a byte if it is an integer.
    fn join_small(&mut self, c: Cell, t: T) -> bool {
        let before = self.of(c);
        // A failed attempt must not leave a mark.
        if !self.agree(before, t, false, 0) {
            return false;
        }
        let fits = self.join_types(c, t);
        if before != self.of(c) && self.endless(c, &mut Vec::new()) {
            // A list would have an address here, but these parts have none.
            self.fatal = Some(Span::default().err("E_TYPE", "a tuple contains itself, use a list"));
            let c = self.root(c) as usize;
            self.cells[c].1 = T::Any;
        }
        fits
    }
    /// Whether one type can hold the values of both, when `strict` without
    /// mixing kinds that are apart so far.
    fn agree(&self, a: T, b: T, strict: bool, depth: u32) -> bool {
        use T::*;
        let inner = |x: Cell, y: Cell| self.agree(self.of(x), self.of(y), strict, depth + 1);
        let whole = |t| matches!(t, Int | Nat | Wide);
        match (a, b) {
            _ if a == b || depth > 20 => true,
            (Any | None, _) | (_, Any | None) => true,
            (Opt(x), y) => self.agree(self.of(x), y, strict, depth + 1),
            (x, Opt(y)) => self.agree(x, self.of(y), strict, depth + 1),
            (List(x), List(y)) => {
                let open = self.of(x) == Any || self.of(y) == Any;
                (open || self.array(x) == self.array(y)) && inner(x, y)
            }
            (Set(x), Set(y)) | (Row(x), Row(y)) => inner(x, y),
            (Dict(k, v, f), Dict(l, w, g)) => {
                (f == g || f < 3 || g < 3) && inner(k, l) && inner(v, w)
            }
            (Tuple(x), Tuple(y)) => {
                let (x, y) = (&self.tuples[x as usize], &self.tuples[y as usize]);
                let same = x.len() == y.len();
                let one = x.iter().chain(y).next();
                same && x.iter().zip(y).all(|(x, y)| inner(*x, *y))
                    || !same && one.is_none_or(|o| x.iter().chain(y).all(|x| inner(*o, *x)))
            }
            (Fixed(x), Fixed(y)) => {
                let (x, y) = (&self.tuples[x as usize], &self.tuples[y as usize]);
                x.len() == y.len() && x.iter().zip(y).all(|(x, y)| inner(*x, *y))
            }
            (Tuple(x), Row(y)) | (Row(y), Tuple(x)) => {
                self.tuples[x as usize].iter().all(|x| inner(*x, y))
            }
            _ if strict => whole(a) && whole(b),
            _ => self.mask(a) != 0 && self.mask(b) != 0,
        }
    }
    /// Whether a value would be a part of itself.
    fn endless(&self, c: Cell, open: &mut Vec<Cell>) -> bool {
        let c = self.root(c);
        if open.contains(&c) {
            return true;
        }
        open.push(c);
        let found = match self.of(c) {
            T::Opt(a) => self.endless(a, open),
            T::Tuple(id) => self.tuples[id as usize]
                .iter()
                .any(|a| self.endless(*a, open)),
            _ => false,
        };
        open.pop();
        found
    }
    fn join_types(&mut self, c: Cell, t: T) -> bool {
        use T::*;
        let now = self.of(c);
        match (now, t) {
            (a, b) if a == b => true,
            (Any, _) => {
                self.put_cell(c, t);
                true
            }
            (_, Any) | (Opt(_), None) | (Wide, Int | Nat) => true,
            (Int, Nat) | (Nat, Int) if self.wide => {
                self.put_cell(c, Wide);
                true
            }
            (Nat, Int) => true,
            (None, Opt(_)) | (Int, Nat) | (Int | Nat, Wide) => {
                self.put_cell(c, t);
                true
            }
            (a, None) | (None, a) => {
                let inner = self.cell(a);
                self.put_cell(c, Opt(inner));
                true
            }
            (Opt(a), Opt(b)) | (List(a), List(b)) | (Set(a), Set(b)) | (Row(a), Row(b)) => {
                self.unify(a, b)
            }
            (Opt(a), _) => self.join(a, t),
            (a, Opt(inner)) => {
                self.put_cell(c, t);
                self.join(inner, a)
            }
            (Dict(k, v, f), Dict(k2, v2, g)) => {
                if g > f {
                    self.put_cell(c, Dict(k, v, g));
                }
                self.unify(k, k2) && self.unify(v, v2)
            }
            (Tuple(a), Tuple(b)) => {
                let (a, b) = (&self.tuples[a as usize], &self.tuples[b as usize]);
                let pairs: Vec<_> = a.iter().copied().zip(b.iter().copied()).collect();
                if a.len() != b.len() {
                    let row = self.cell(Any);
                    self.put_cell(c, Row(row));
                    return self.join(c, now) && self.join(c, t);
                }
                pairs.into_iter().all(|(x, y)| self.unify(x, y))
            }
            (Fixed(a), Fixed(b)) => {
                let (a, b) = (&self.tuples[a as usize], &self.tuples[b as usize]);
                let pairs: Vec<_> = a.iter().copied().zip(b.iter().copied()).collect();
                pairs.into_iter().all(|(x, y)| self.unify(x, y))
            }
            (Row(a), Tuple(b)) => {
                let cells = self.tuples[b as usize].clone();
                cells.into_iter().all(|x| self.join(a, self.of(x)))
            }
            (Tuple(_), Row(_)) => {
                self.put_cell(c, t);
                self.join(c, now)
            }
            _ if self.mask(now) != 0 && self.mask(t) != 0 => {
                self.put_cell(c, Mix(self.mask(now) | self.mask(t)));
                true
            }
            _ => false,
        }
    }
    fn merge(&mut self, c: Cell, t: T, what: &str, at: Span) -> Result<()> {
        let now = self.of(c);
        if self.join(c, t) {
            return Ok(());
        }
        let (a, b) = (self.show(now), self.show(t));
        Err(at.err("E_TYPE", format!("{what} is {a} elsewhere and {b} here")))
    }
    /// The elements of one list go into another one.
    fn pour(&mut self, c: Cell, from: Cell, at: Span) -> Result<()> {
        let t = self.of(from);
        if !self.thin(from) {
            return self.merge(c, t, "an element", at);
        }
        self.lay(c, t, at)
    }
    fn lay(&mut self, c: Cell, t: T, at: Span) -> Result<()> {
        if self.join_small(c, t) {
            return Ok(());
        }
        self.merge(c, t, "an element", at)
    }
    /// Whether a value is an integer that fits into a byte for sure.
    fn tiny(&self, v: &Value) -> bool {
        v.t == T::Int
            && match v.p[0] {
                Src::K(k) => k < 256,
                Src::R(r) => matches!(self.b.m.regs[r as usize], Ty::Bool | Ty::U(8)),
            }
    }
    fn show(&self, t: T) -> String {
        self.describe(t, 0)
    }
    fn describe(&self, t: T, depth: usize) -> String {
        let c = |c: Cell| self.describe(self.of(c), depth + 1);
        if depth > 8 {
            return "...".into();
        }
        match t {
            T::Any => "unknown".into(),
            T::None => "None".into(),
            T::Bool => "bool".into(),
            T::Int => "int".into(),
            T::Nat => "u64".into(),
            T::Wide => "int".into(),
            T::Float => "float".into(),
            T::Str => "str".into(),
            T::Bytes => "bytes".into(),
            T::Found(_) => "a match".into(),
            T::List(a) if self.array(a) => "bytearray".into(),
            T::List(a) => format!("list[{}]", c(a)),
            T::Set(a) => format!("set[{}]", c(a)),
            T::Dict(k, v, _) => format!("dict[{}, {}]", c(k), c(v)),
            T::Opt(a) => format!("{} | None", c(a)),
            T::Row(a) => format!("tuple[{}, ...]", c(a)),
            T::Mix(m) => {
                let names = ["bool", "int", "float", "str", "bytes"];
                let all = names.iter().enumerate().filter(|(i, _)| m >> i & 1 != 0);
                all.map(|(_, s)| *s).collect::<Vec<_>>().join(" | ")
            }
            T::Tuple(id) => {
                let v: Vec<_> = self.tuples[id as usize].iter().map(|x| c(*x)).collect();
                format!("tuple[{}]", v.join(", "))
            }
            T::Fixed(id) => {
                let v: Vec<_> = self.tuples[id as usize].iter().map(|x| c(*x)).collect();
                format!("list of {} values, {}", v.len(), v.join(", "))
            }
        }
    }
    /// A name for the type that tells containers with different cells apart.
    fn key(&self, t: T) -> String {
        match t {
            T::List(a) => format!("L{}", self.root(a)),
            T::Set(a) => format!("S{}", self.root(a)),
            T::Row(a) => format!("R{}", self.root(a)),
            T::Opt(a) => format!("O{}", self.root(a)),
            T::Dict(k, v, f) => format!("D{}.{}.{f}", self.root(k), self.root(v)),
            T::Tuple(id) => self.tuples[id as usize]
                .iter()
                .map(|c| format!("T{}", self.root(*c)))
                .collect(),
            T::Fixed(id) => format!("F{}.", self.key(T::Tuple(id))),
            _ => format!("{t:?}"),
        }
    }
    fn elements(&self, t: T) -> Vec<T> {
        match t {
            T::Tuple(id) | T::Fixed(id) => self.tuples[id as usize]
                .iter()
                .map(|c| self.of(*c))
                .collect(),
            _ => Vec::new(),
        }
    }
    /// The registers that hold a value.
    fn parts(&self, t: T) -> Vec<Ty> {
        match t {
            T::None => vec![],
            T::Bool => vec![Ty::Bool],
            T::Any | T::Int => vec![I64],
            T::Float => vec![Ty::F(64)],
            T::Nat | T::List(_) | T::Row(_) | T::Set(_) | T::Dict(..) | T::Fixed(_) => vec![U64],
            T::Wide => vec![U64, I64],
            T::Str | T::Bytes => vec![U64; 2],
            T::Found(_) => vec![U64; 3],
            T::Mix(m) => vec![U64; 1 + Self::width(m)],
            T::Opt(c) => {
                let mut v = vec![Ty::Bool];
                v.extend(self.parts(self.of(c)));
                v
            }
            T::Tuple(id) => {
                let all = self.tuples[id as usize].iter();
                all.flat_map(|c| self.parts(self.of(*c))).collect()
            }
        }
    }
    fn zero(&mut self, t: T) -> Value {
        let n = self.parts(t).len();
        Value {
            t,
            p: vec![Src::K(0); n],
        }
    }
    fn fresh(&mut self, t: T) -> Vec<Reg> {
        self.parts(t).into_iter().map(|t| self.b.reg(t)).collect()
    }
    fn hold(&mut self, regs: &[Reg], v: &Value) {
        for (d, s) in regs.iter().zip(&v.p) {
            self.b.set(*d, *s);
        }
    }
    /// A copy that later assignments to variables do not change.
    fn keep(&mut self, v: &Value) -> Value {
        if v.p.iter().all(|s| matches!(s, Src::K(_))) {
            return v.clone();
        }
        let regs = self.fresh(v.t);
        self.hold(&regs, v);
        let p: Vec<_> = regs.into_iter().map(Src::R).collect();
        Value { t: v.t, p }
    }

    // Errors at run time.
    fn kind(&self, name: &str) -> Option<usize> {
        self.kinds.iter().position(|k| k.0 == name)
    }
    fn covers(&self, general: usize, mut kind: usize) -> bool {
        while kind != general && kind != 0 {
            kind = self.kind(self.kinds[kind].1).unwrap_or(0);
        }
        kind == general && kind != 0
    }
    fn library_code(&self) -> bool {
        self.insts[self.me].library
    }
    /// Where an exception goes that is raised here, if anything waits for it.
    fn handler(&self) -> Option<u32> {
        let out = self.caught.contains(&self.me).then_some(self.out);
        self.handlers.last().copied().or(out)
    }
    /// Raise an exception unless `a op b` holds.
    #[allow(clippy::too_many_arguments)]
    fn check(&mut self, op: Bin, ty: Ty, a: Src, b: Src, code: &str, at: Span) {
        let (kind, message) = match code {
            "R_BOUNDS" => ("IndexError", "index out of range"),
            "R_ZERO" => ("ZeroDivisionError", "division by zero"),
            "R_LARGE" => ("OverflowError", "the result is too large"),
            "R_KEY" => ("KeyError", "missing key"),
            "R_UNSET" => ("NameError", "a name is not defined"),
            "R_NONE" => ("TypeError", "the value is None"),
            "R_TYPE" => ("TypeError", "the value has another type"),
            "R_ATTRIBUTE" => ("AttributeError", "the value has no such method"),
            "R_ASSERT" => ("AssertionError", ""),
            "R_EMPTY" => ("IndexError", "pop from empty list"),
            "R_END" => ("EOFError", "end of input"),
            _ => ("ValueError", "invalid value"),
        };
        self.can_raise();
        match self.handler() {
            Some(to) => {
                let label = self.b.label();
                self.b.branch(op, ty, a, b, false, label);
                let kind = self.kind(kind).unwrap();
                let trap = self.b.trap(code, at.start);
                self.cold.push(Cold {
                    label,
                    kind,
                    message,
                    trap,
                    to,
                });
            }
            None => self.b.guard(op, ty, a, b, code, at.start),
        }
    }
    /// Callers of a library function look for an exception only if it has any.
    fn can_raise(&mut self) {
        if self.library_code() && self.throws.insert(self.me) {
            self.changed = true;
        }
    }
    /// Stop unless `a op b` holds. No handler sees this, because the program
    /// would go on where Python has no error.
    fn limit(&mut self, op: Bin, ty: Ty, a: Src, b: Src, code: &str, at: Span) {
        self.b.guard(op, ty, a, b, code, at.start);
    }
    fn word(&mut self, at: u64) -> Src {
        let d = self.b.reg(U64);
        let at = at as u32;
        self.b.ops.push(Op::Addr { d, at, data: false });
        Src::R(d)
    }
    /// Words in storage for a moment, always the same ones.
    fn scratch(&mut self, n: usize) -> u32 {
        let (at, room) = self.scratch;
        if n <= room {
            return at;
        }
        self.scratch = (self.storage, n);
        self.storage += 8 * n as u32;
        self.scratch.0
    }
    fn get_static(&mut self, at: u64) -> Src {
        let base = self.word(at);
        self.b.load(U64, base, Src::K(0))
    }
    fn set_static(&mut self, at: u64, v: Src) {
        let base = self.word(at);
        self.b.store(U64, base, Src::K(0), v);
    }
    fn set_error(&mut self, e: [Src; 3]) {
        for (i, v) in e.into_iter().enumerate() {
            self.set_static(at::ERROR + 8 * i as u64, v);
        }
    }
    fn set_trap(&mut self, trap: u32) {
        let text = format!("{}\n", self.b.m.traps[trap as usize]);
        let t = self.b.text(text.as_bytes());
        self.set_static(at::TRAP, t.base);
        self.set_static(at::TRAP + 8, t.len);
    }
    /// Report an exception that nobody handles.
    fn uncaught(&mut self) {
        let fd = Src::K(2);
        let (p, n) = (
            self.get_static(at::MESSAGE),
            self.get_static(at::MESSAGE + 8),
        );
        let quiet = self.b.label();
        self.b.branch(Bin::Eq, U64, n, Src::K(0), true, quiet);
        self.b.host(Host::PutS, &[fd, p, n, Src::K(1)], []);
        self.b.mark(quiet);
        if self.leaves {
            let kind = self.get_static(at::ERROR);
            let error = self.b.label();
            let exit = self.kind("SystemExit").unwrap() as u64;
            self.b.branch(Bin::Ne, U64, kind, Src::K(exit), true, error);
            let status = self.get_static(at::STATUS);
            let v = self.b.convert(I64, Ty::I(32), status);
            self.b.ops.push(Op::Exit { v });
            self.b.mark(error);
        }
        let (p, n) = (self.get_static(at::TRAP), self.get_static(at::TRAP + 8));
        self.b.host(Host::Write, &[fd, p, n], []);
        self.b.ops.push(Op::Exit { v: Src::K(101) });
    }
    /// Pass on an exception that is stored already.
    fn forward(&mut self) {
        match self.handler() {
            Some(to) => self.b.jump(to),
            None => self.uncaught(),
        }
    }

    // Variables.
    fn var(&mut self, cell: Cell, home: Option<u32>, flag: bool) -> usize {
        let flag = (flag && home.is_none()).then(|| self.b.reg(Ty::Bool));
        self.vars.push(Var {
            cell,
            regs: Vec::new(),
            home,
            flag,
        });
        self.vars.len() - 1
    }
    fn regs(&mut self, v: usize) -> Vec<Reg> {
        let t = self.of(self.vars[v].cell);
        if self.vars[v].regs.len() != self.parts(t).len() {
            // First use, or the type grew and another pass follows.
            self.vars[v].regs = self.fresh(t);
        }
        self.vars[v].regs.clone()
    }
    /// Whether a name certainly has a value here.
    fn assigned(&self, name: &str) -> bool {
        let here = self.scopes.iter().rev().find_map(|s| s.get(name));
        self.scopes.is_empty()
            || here.is_some_and(|v| self.known.set.contains(v))
            || self.handed(name)
    }
    /// Whether an outer variable has a value at every call of this function.
    fn handed(&self, name: &str) -> bool {
        let given = self.given.get(&self.me).zip(self.owner(name));
        given.is_some_and(|(g, f)| f != self.me && g.contains(&(f, name)))
    }
    /// Shared variables that certainly have a value here.
    fn sure(&self) -> BTreeSet<(usize, &'a str)> {
        let mut all = self.given.get(&self.me).cloned().unwrap_or_default();
        // Every call of this function starts with its own variables unset.
        all.retain(|(f, _)| *f != self.me);
        for (name, v) in &self.scopes[0] {
            if self.vars[*v].home.is_some()
                && self.known.set.contains(v)
                && let Some(f) = self.owner(name)
            {
                all.insert((f, name));
            }
        }
        all
    }
    /// The variable of a name in this function or around it.
    fn find(&mut self, name: &'a str) -> Option<usize> {
        if let Some(v) = self.scopes.iter().rev().find_map(|s| s.get(name)) {
            return Some(*v);
        }
        let f = self.owner(name)?;
        let key = (f, 0, name);
        let cell = match self.named.get(&key) {
            Some(c) => *c,
            None => {
                let c = self.cell(T::Any);
                self.named.insert(key, c);
                c
            }
        };
        let home = self.insts[f].shared.contains(name).then(|| {
            if let Some(at) = self.homes.get(&(f, name)) {
                return *at;
            }
            let n = self.parts(self.of(cell)).len() as u32;
            let at = self.storage;
            self.storage += 8 + 8 * n;
            self.homes.insert((f, name), at);
            at
        });
        let flag = self.flagged.contains(&(self.me, name));
        let v = self.var(cell, home, flag);
        self.scopes[0].insert(name, v);
        Some(v)
    }
    /// The variable that holds a version of another one.
    fn version(&mut self, v: usize, k: u32) -> usize {
        if k == 0 {
            return v;
        }
        let key = (v, k);
        if let Some(v) = self.versions.get(&key) {
            return *v;
        }
        let key_cell = (usize::MAX - k as usize, self.vars[v].cell as usize, "");
        let cell = match self.named.get(&key_cell) {
            Some(c) => *c,
            None => {
                let c = self.cell(T::Any);
                self.named.insert(key_cell, c);
                c
            }
        };
        let new = self.var(cell, None, false);
        self.versions.insert(key, new);
        new
    }
    fn read_var(&mut self, v: usize, name: &'a str, at: Span) -> Value {
        let sure = self.known.set.contains(&v) || self.library_code();
        if let Some(home) = self.vars[v].home {
            let t = self.of(self.vars[v].cell);
            let base = self.word(home.into());
            if !sure && !self.handed(name) {
                let set = self.b.load(U64, base, Src::K(0));
                self.check(Bin::Ne, U64, set, Src::K(0), "R_UNSET", at);
            }
            let types = self.parts(t);
            let mut p = Vec::new();
            for (i, ty) in types.into_iter().enumerate() {
                p.push(self.load_word(ty, base, Src::K(1 + i as u64)));
            }
            return Value { t, p };
        }
        if !sure {
            if let Some(flag) = self.vars[v].flag {
                self.check(Bin::Ne, Ty::Bool, Src::R(flag), Src::K(0), "R_UNSET", at);
            } else if self.flagged.insert((self.me, name)) {
                self.changed = true;
            }
        }
        let first = self.vars[v].cell;
        let k = match self.loose.contains(&first) {
            true => 0,
            false => self.known.version(first),
        };
        if k == MIXED {
            if self.mixable(v) {
                return Value::new(T::Any, &[Src::K(0)]);
            }
            let text = format!("'{name}' has another type on one of the ways to this place");
            self.errors.push(at.err("E_TYPE", text));
            return Value::new(T::Any, &[Src::K(0)]);
        }
        let v = self.version(v, k);
        let t = self.of(self.vars[v].cell);
        let p = self.regs(v).into_iter().map(Src::R).collect();
        Value { t, p }
    }
    /// Let one type hold all versions of a variable, if there is one.
    fn mixable(&mut self, v: usize) -> bool {
        let first = self.vars[v].cell;
        let all = (1..).map_while(|k| self.versions.get(&(v, k)));
        let all: Vec<T> = all.map(|v| self.of(self.vars[*v].cell)).collect();
        let fits = |a: T, b: T| self.agree(a, b, false, 0);
        let good = all
            .iter()
            .all(|a| all.iter().all(|b| fits(*a, *b)) && fits(self.of(first), *a));
        if good && self.loose.insert(first) {
            self.changed = true;
        }
        good
    }
    fn write_var(&mut self, v: usize, name: &str, value: &Value, at: Span) -> Result<()> {
        let first = self.vars[v].cell;
        if let Some(home) = self.vars[v].home {
            self.merge(first, value.t, &format!("'{name}'"), at)?;
            let value = self.coerce(value, self.of(first), at);
            let base = self.word(home.into());
            for (i, s) in value.p.iter().enumerate() {
                self.b.store(U64, base, Src::K(1 + i as u64), *s);
            }
            self.b.store(U64, base, Src::K(0), Src::K(1));
            self.known.insert(v);
            return Ok(());
        }
        let loose = self.loose.contains(&first);
        if loose {
            self.merge(first, value.t, &format!("'{name}'"), at)?;
        }
        let site = (self.me, at.start);
        let mut k = self.split.get(&site).copied().unwrap_or_else(|| {
            // A type that is not known yet most likely stays what it was.
            let now = self.known.version(first);
            let fits = now != MIXED && now != 0;
            let cell = fits.then(|| self.versions.get(&(v, now))).flatten();
            let t = cell.map(|v| self.of(self.vars[*v].cell));
            if t.is_some_and(|t| self.agree(t, value.t, true, 0)) {
                self.split.insert(site, now);
                now
            } else {
                0
            }
        });
        if loose {
            k = 0;
        }
        let mut slot = self.version(v, k);
        while !loose && !self.agree(self.of(self.vars[slot].cell), value.t, true, 0)
            || !self.join(self.vars[slot].cell, value.t)
        {
            k += 1;
            slot = self.version(v, k);
            self.split.insert(site, k);
            self.changed = true;
        }
        let value = self.coerce(value, self.of(self.vars[slot].cell), at);
        let regs = self.regs(slot);
        self.hold(&regs, &value);
        if let Some(flag) = self.vars[v].flag {
            self.b.set(flag, Src::K(1));
        }
        self.known.insert(v);
        self.known.now.insert(first, k);
        self.wrote.push((first, k));
        Ok(())
    }
    /// Enter a loop: what its body leaves with another version is mixed here.
    fn enter(&mut self, n: &Node) -> usize {
        let key = std::ptr::from_ref(n) as usize;
        for (_, _, c) in self
            .turned
            .range((self.me, key, 0)..=(self.me, key, Cell::MAX))
        {
            self.known.now.insert(*c, MIXED);
        }
        self.wrote.len()
    }
    /// Leave the loop, with the state from its start.
    fn turn(&mut self, n: &Node, from: usize, before: State) {
        let key = std::ptr::from_ref(n) as usize;
        for (c, k) in &self.wrote[from..] {
            let old = before.version(*c);
            if old != MIXED && old != *k {
                self.turned.insert((self.me, key, *c));
                self.changed = true;
            }
        }
        self.known = before;
    }
    /// The state after an exception somewhere since `from`.
    fn fallen(&self, from: usize, before: &State) -> State {
        let mut state = before.clone();
        for (c, k) in &self.wrote[from..] {
            if before.version(*c) != *k {
                state.now.insert(*c, MIXED);
            }
        }
        state
    }

    fn function(&mut self, i: usize) -> Result<()> {
        let f = &self.insts[i];
        let (params, body, ret_type) = (f.params, f.body, f.ret_type);
        let (library, cached, ret, place) = (f.library, f.cached, f.ret, f.place.unwrap());
        self.me = i;
        self.vars.clear();
        self.scopes = vec![HashMap::default()];
        self.known = State::default();
        self.versions.clear();
        self.wrote.clear();
        self.loops.clear();
        self.handlers.clear();
        self.active.clear();
        self.saved.clear();
        self.fences.clear();
        (self.memo, self.lost) = (None, None);
        self.out = self.b.label();
        let mut regs = Vec::new();
        if i == 0 {
            self.prologue();
        }
        let start = self.b.ops.len();
        let grouped = self.group.get(i).copied().unwrap_or(0);
        if i != 0 && !library {
            for (home, words, fresh) in self.owned() {
                let base = self.word(home.into());
                if grouped != 0 {
                    let mut old = Vec::new();
                    for k in 0..words {
                        let d = self.b.reg(U64);
                        let i = Src::K(k.into());
                        self.b.ops.push(Op::Load {
                            ty: U64,
                            d,
                            base,
                            i,
                        });
                        old.push(d);
                    }
                    self.saved.push((home, old));
                }
                if fresh {
                    self.b.store(U64, base, Src::K(0), Src::K(0));
                }
            }
        }
        for (k, p) in params.iter().enumerate() {
            let [name, ty, _] = p.list()? else { continue };
            let id = name.atom()?;
            let v = self.find(id).unwrap();
            let cell = self.vars[v].cell;
            if library {
                let t = self.insts[i].exact[k];
                self.join(cell, t);
            } else if !ty.is("_") {
                let t = self.annotation(ty);
                self.merge(cell, t, &format!("'{id}'"), name.span)?;
            }
            let t = self.of(cell);
            if self.vars[v].home.is_some() {
                let own = self.fresh(t);
                let p = own.iter().map(|r| Src::R(*r)).collect();
                regs.extend(own);
                self.write_var(v, id, &Value { t, p }, name.span)?;
            } else {
                // A variable without parts still needs to be there.
                regs.extend(self.regs(v));
                if let Some(flag) = self.vars[v].flag {
                    self.b.set(flag, Src::K(1));
                }
            }
            self.known.insert(v);
        }
        if let Some(ty) = ret_type {
            let t = self.annotation(ty);
            if t != T::None {
                self.merge(ret, t, "the result", ty.span)?;
            }
        }
        self.level = (grouped != 0).then(|| self.b.reg(U64));
        regs.extend(self.level);
        if cached {
            self.memo = Some(self.recall(params)?);
        }
        let falls = self.block(body)?;
        if falls {
            if i != 0 && self.of(ret) != T::Any {
                self.join(ret, T::None);
            }
            let none = Value::none();
            if self.of(ret) != T::Any {
                self.remember(&none, Span::default())?;
            }
            self.leave(&none, Span::default())?;
        }
        self.chill();
        let out = self.out;
        self.b.mark(out);
        self.restore();
        let t = self.of(ret);
        let zero = if i == 0 {
            vec![Src::K(0)]
        } else {
            self.zero(t).p
        };
        self.b.ops.push(Op::Ret { v: zero.into() });
        if let Some(lost) = self.lost {
            self.b.mark(lost);
            self.uncaught();
        }
        let taken: BTreeSet<Reg> = regs.iter().copied().collect();
        // A variable starts without a value, and its registers must too.
        let mut first = Vec::new();
        for v in &self.vars {
            let own = v.regs.iter().chain(&v.flag);
            first.extend(own.filter(|r| !taken.contains(r)).map(|d| Op::Set {
                d: *d,
                s: Src::K(0),
            }));
        }
        let n = first.len() as u32;
        self.b.ops.splice(start..start, first);
        for l in &mut self.b.labels {
            if *l >= start as u32 && *l != u32::MAX {
                *l += n;
            }
        }
        let returns = if i == 0 { vec![I32] } else { self.parts(t) };
        let func = Func {
            ops: self.b.finish(),
            params: regs,
            returns,
            group: grouped,
            rare: library
                && (matches!(self.insts[i].name, "_room" | "_parse_any")
                    || self.insts[i].name.ends_with("_slow")),
        };
        self.made.push((place, func));
        Ok(())
    }
    fn prologue(&mut self) {
        let base = self.get_static(at::HEAP);
        self.set_static(at::TOP, base);
    }
    /// Blocks for failed checks, away from the main path.
    fn chill(&mut self) {
        for c in std::mem::take(&mut self.cold) {
            self.b.mark(c.label);
            let t = self.b.text(c.message.as_bytes());
            self.set_error([Src::K(c.kind as u64), t.base, t.len]);
            self.set_trap(c.trap);
            self.b.jump(c.to);
        }
    }
    /// Put back what the variables held before this call.
    fn restore(&mut self) {
        for (home, old) in self.saved.clone() {
            let base = self.word(home.into());
            for (k, r) in old.into_iter().enumerate() {
                self.b.store(U64, base, Src::K(k as u64), Src::R(r));
            }
        }
    }
    fn leave(&mut self, v: &Value, at: Span) -> Result<()> {
        if self.me == 0 {
            self.b.ops.push(Op::Ret {
                v: [Src::K(0)].into(),
            });
            return Ok(());
        }
        let ret = self.insts[self.me].ret;
        let t = self.of(ret);
        let t = if t == T::Any { T::None } else { t };
        let v = self.coerce(v, t, at);
        self.restore();
        self.b.ops.push(Op::Ret { v: v.p.into() });
        Ok(())
    }

    // Statements. Each tells whether the next one can be reached.
    fn block(&mut self, nodes: &'a [Node<'a>]) -> Result<bool> {
        for n in nodes {
            match self.statement(n) {
                Ok(true) => {}
                Ok(false) => return Ok(false),
                Err(e) if self.library_code() => {
                    let f = self.insts[self.me].name;
                    return Err(Span::default().err(e.code, format!("library {f}: {}", e.message)));
                }
                Err(e) => self.errors.push(e),
            }
        }
        Ok(true)
    }
    fn body(&mut self, n: &'a Node<'a>) -> Result<bool> {
        self.block(&n.list()?[1..])
    }
    fn plain<X>(&self, n: &Node, text: &str) -> Result<X> {
        Err(n.span.err("E_PLAIN", text))
    }
    fn statement(&mut self, n: &'a Node<'a>) -> Result<bool> {
        let Ok((op, args)) = n.call() else {
            self.expr(n)?;
            return Ok(true);
        };
        let span = n.span;
        match (op, args) {
            ("=", [target, value]) if self.rename(target, value) => {}
            ("=", [target, value]) if self.fill_slice(target, value)? => {}
            ("=", [targets @ .., value]) => {
                let v = self.expr(value)?;
                let many = targets.len() > 1 || targets[0].list().is_ok();
                let v = if many { self.keep(&v) } else { v };
                for t in targets {
                    self.assign(t, &v)?;
                }
            }
            ("typed", [target, ty, rest @ ..]) => {
                let t = self.annotation(ty);
                if let [value] = rest {
                    let v = self.expr(value)?;
                    let c = self.cell_at(n, "");
                    self.merge(c, t, "the type", ty.span)?;
                    self.merge(c, v.t, "the value", value.span)?;
                    let v = self.coerce(&v, self.of(c), value.span);
                    self.assign(target, &v)?;
                }
            }
            ("update", [op, target, value]) => self.update(op.atom()?, target, value, span)?,
            ("do", body) => return self.block(body),
            ("if", [test, yes, rest @ ..]) => {
                if let Some(v) = self.fixed(test) {
                    return match (v, rest) {
                        (true, _) => self.body(yes),
                        (false, [no]) => self.body(no),
                        _ => Ok(true),
                    };
                }
                let (other, end) = (self.b.label(), self.b.label());
                self.cond(test, false, other)?;
                let before = self.known.clone();
                let a = self.body(yes)?;
                let after = std::mem::replace(&mut self.known, before);
                if a && !rest.is_empty() {
                    self.b.jump(end);
                }
                self.b.mark(other);
                let b = match rest {
                    [no] => self.body(no)?,
                    _ => true,
                };
                self.b.mark(end);
                match (a, b) {
                    (true, true) => self.known = self.known.meet(&after),
                    (true, false) => self.known = after,
                    _ => {}
                }
                return Ok(a || b);
            }
            ("while", [test, body, rest @ ..]) => {
                let (head, stop, end) = (self.b.label(), self.b.label(), self.b.label());
                let fixed = self.fixed(test);
                let wrote = self.enter(n);
                self.b.mark(head);
                let from = self.b.ops.len();
                if fixed != Some(true) {
                    self.cond(test, false, stop)?;
                }
                let before = self.known.clone();
                self.loops.push((end, head));
                self.body(body)?;
                self.loops.pop();
                self.b.jump(head);
                self.b.mark(stop);
                self.turn(n, wrote, before);
                let mut falls = fixed != Some(true);
                if let [other] = rest {
                    falls &= self.body(other)?;
                }
                self.b.mark(end);
                return Ok(falls || self.jumps(from, end));
            }
            ("for", [target, source, body, rest @ ..]) => {
                let mut it = self.open(source)?;
                let (head, stop, end) = (self.b.label(), self.b.label(), self.b.label());
                let wrote = self.enter(n);
                self.b.mark(head);
                let from = self.b.ops.len();
                let v = self.step(&mut it, stop, source.span)?;
                let before = self.known.clone();
                self.assign(target, &v)?;
                self.loops.push((end, head));
                self.body(body)?;
                self.loops.pop();
                self.b.jump(head);
                self.b.mark(stop);
                self.turn(n, wrote, before);
                let mut falls = true;
                if let [other] = rest {
                    falls = self.body(other)?;
                }
                self.b.mark(end);
                return Ok(falls || self.jumps(from, end));
            }
            ("break" | "continue", []) => {
                let Some((end, head)) = self.loops.last().copied() else {
                    return Err(span.err("E_SYNTAX", format!("{op} outside a loop")));
                };
                if self.fences.last().is_some_and(|n| *n >= self.loops.len()) {
                    return self.plain(n, "leaving a try with finally is not supported");
                }
                self.b.jump(if op == "break" { end } else { head });
                return Ok(false);
            }
            ("pass" | "import" | "from" | "global" | "nonlocal", _) => {
                if matches!(op, "import" | "from") {
                    self.import(args[0].atom()?, n)?;
                    imported(op, &args[0])
                        .into_iter()
                        .for_each(|s| self.bind(s));
                }
            }
            ("def", [name, params, ..]) => {
                self.defaults(name.atom()?, params)?;
                self.bind(name.atom()?);
            }
            ("decorate", [what, def]) => {
                let Ok(("def", [name, ..])) = def.call() else {
                    return self.plain(n, "only functions can have a decorator");
                };
                let f = self.functions.get(&(self.me, name.atom()?));
                if f.is_none_or(|f| !self.insts[*f].cached) {
                    return self.plain(what, "the only decorators are cache and lru_cache");
                }
                return self.statement(def);
            }
            ("class", [name, ..]) => {
                if self.kind(name.atom()?).is_none() || args.len() == 2 {
                    return self.plain(n, "classes are not supported, use tuples, lists or dicts");
                }
            }
            ("return", rest) => {
                if self.me == 0 {
                    return Err(span.err("E_SYNTAX", "return outside a function"));
                }
                if !self.fences.is_empty() {
                    return self.plain(n, "leaving a try with finally is not supported");
                }
                let v = match rest {
                    [v] => self.expr(v)?,
                    _ => Value::none(),
                };
                let ret = self.insts[self.me].ret;
                self.merge(ret, v.t, "the result", span)?;
                self.remember(&v, span)?;
                self.leave(&v, span)?;
                return Ok(false);
            }
            ("raise", rest) => {
                self.raise(rest, span)?;
                return Ok(false);
            }
            ("assert", [test, rest @ ..]) => {
                let fine = self.b.label();
                self.cond(test, true, fine)?;
                let text = match rest {
                    [v] => {
                        let v = self.expr(v)?;
                        self.text(&v, span)?
                    }
                    _ => self.literal(""),
                };
                self.throw("AssertionError", &text, "R_ASSERT", span);
                self.b.mark(fine);
            }
            ("del", args) => {
                for t in args {
                    let Ok(("index", [c, i])) = t.call() else {
                        return self.plain(t, "del takes an element such as d[key]");
                    };
                    self.remove(c, i, t.span)?;
                }
            }
            ("try", args) => return self.attempt(args),
            _ => {
                self.expr(n)?;
                return Ok(!self.ends(n));
            }
        }
        Ok(true)
    }
    /// Whether any jump since `from` goes to a label.
    fn jumps(&self, from: usize, label: u32) -> bool {
        self.b.ops[from..]
            .iter()
            .any(|op| matches!(op, Op::Jump { to } | Op::Branch { to, .. } if *to == label))
    }
    /// Whether an expression statement is a call that never returns.
    fn ends(&self, n: &Node) -> bool {
        let Ok(("call", [f, ..])) = n.call() else {
            return false;
        };
        match f.call() {
            Ok((".", [m, name])) => m.is("sys") && name.is("exit"),
            _ => (f.is("exit") || f.is("quit")) && self.builtin(f.atom().unwrap_or("")),
        }
    }
    /// The value of a test that is known now.
    fn fixed(&mut self, n: &'a Node<'a>) -> Option<bool> {
        if n.is("True") || n.is("1") {
            return Some(true);
        }
        if n.is("False") || n.is("0") {
            return Some(false);
        }
        // The usual guard around the main function.
        match n.call() {
            Ok(("==", [a, b])) if a.is("__name__") => {
                Some(matches!(&b.form, Form::Text(s) if &**s == "__main__"))
            }
            // Asked by the library about a list.
            Ok(("call", [f, xs])) if f.is("_thin") && self.library_code() => {
                let T::List(c) = self.expr(xs).ok()?.t else {
                    return None;
                };
                Some(self.thin(c))
            }
            _ => None,
        }
    }
    fn assign(&mut self, target: &'a Node<'a>, v: &Value) -> Result<()> {
        let span = target.span;
        if let Ok(name) = target.atom() {
            target.name()?;
            let Some(var) = self.find(name) else {
                return Err(span.err("E_NAME", format!("unknown name '{name}'")));
            };
            return self.write_var(var, name, v, span);
        }
        match target.call()? {
            ("tuple" | "list", items) => self.unpack(items, v, span),
            ("index", [c, i]) => {
                let c = self.expr(c)?;
                let i = self.expr(i)?;
                self.set_item(&c, &i, v, span)
            }
            ("slice", [c, from, to, step @ ..]) => {
                let step = step.first();
                self.set_slice(c, from, to, step, v, span)
            }
            _ => self.plain(target, "cannot assign to this"),
        }
    }
    fn unpack(&mut self, items: &'a [Node<'a>], v: &Value, span: Span) -> Result<()> {
        // None has no values to unpack.
        let v = &match v.t {
            T::Opt(c) if matches!(self.of(c), T::Tuple(_) | T::Fixed(_)) => self.unwrap(v, span),
            _ => v.clone(),
        };
        let v = &self.peek(v);
        let star = items
            .iter()
            .position(|n| matches!(n.call(), Ok(("*", [_]))));
        if let (T::Tuple(_), None) = (v.t, star) {
            let types = self.elements(v.t);
            if types.len() != items.len() {
                let text = format!("{} names for {} values", items.len(), types.len());
                return Err(span.err("E_TYPE", text));
            }
            let mut at = 0;
            for (n, t) in items.iter().zip(types) {
                let size = self.parts(t).len();
                let p = v.p.get(at..at + size).unwrap_or_default().to_vec();
                at += size;
                self.assign(n, &Value { t, p })?;
            }
            return Ok(());
        }
        if v.t == T::Any {
            for n in items {
                let n = n.call().ok().filter(|c| c.0 == "*").map_or(n, |c| &c.1[0]);
                self.assign(n, v)?;
            }
            return Ok(());
        }
        let list = self.list_of(v, span)?;
        let n = self.length(&list);
        let count = Src::K((items.len() - usize::from(star.is_some())) as u64);
        let op = if star.is_some() { Bin::Ge } else { Bin::Eq };
        self.check(op, U64, n, count, "R_VALUE", span);
        for (i, target) in items.iter().enumerate() {
            let i = i as u64;
            let behind = Src::K(items.len() as u64 - i);
            let v = match star {
                Some(s) if s as u64 == i => {
                    let rest = Src::K(items.len() as u64 - i - 1);
                    let end = self.b.bin(Bin::Sub, U64, n, rest);
                    let part = self.part_of(&list, Src::K(i), end, span)?;
                    self.assign(&target.call()?.1[0], &part)?;
                    continue;
                }
                Some(s) if (s as u64) < i => {
                    let at = self.b.bin(Bin::Sub, U64, n, behind);
                    self.element(&list, at)
                }
                _ => self.element(&list, Src::K(i)),
            };
            self.assign(target, &v)?;
        }
        Ok(())
    }

    // Exceptions.
    /// Raise with a kind and a text that are known here.
    fn throw(&mut self, kind: &str, text: &Value, code: &str, at: Span) {
        let kind = self.kind(kind).unwrap_or(2);
        let trap = self.b.trap(code, at.start);
        self.set_error([Src::K(kind as u64), text.p[0], text.p[1]]);
        self.set_trap(trap);
        self.forward();
    }
    fn raise(&mut self, args: &'a [Node<'a>], span: Span) -> Result<()> {
        let Some(e) = args.first() else {
            let Some(e) = self.active.last().copied() else {
                return Err(span.err("E_SYNTAX", "there is no exception to raise again"));
            };
            self.set_error(e);
            self.forward();
            return Ok(());
        };
        let (name, args) = match e.call() {
            Ok(("call", [name, args @ ..])) => (name, args),
            _ => (e, &[][..]),
        };
        if name.is("SystemExit") {
            return self.exit(args, span);
        }
        if let (Ok(id), Some(_), []) = (name.atom(), self.active.last(), args)
            && self.kind(id).is_none()
        {
            return self.raise(&[], span);
        }
        let id = name.atom().unwrap_or("");
        if self.kind(id).is_none() {
            return Err(name.span.err("E_NAME", format!("unknown exception '{id}'")));
        }
        let text = match args {
            [] => self.literal(""),
            [v, ..] => {
                let v = self.expr(v)?;
                self.text(&v, span)?
            }
        };
        self.throw(id, &text, "R_RAISE", span);
        Ok(())
    }
    fn attempt(&mut self, args: &'a [Node<'a>]) -> Result<bool> {
        let find = |what| {
            args[1..]
                .iter()
                .find(|n| matches!(n.call(), Ok((op, _)) if op == what))
        };
        let (other, last) = (find("else"), find("finally"));
        let clauses: Vec<_> = args[1..]
            .iter()
            .filter_map(|n| n.call().ok().filter(|c| c.0 == "except").map(|c| c.1))
            .collect();
        let (caught, guarded, end) = (self.b.label(), self.b.label(), self.b.label());
        if last.is_some() {
            self.handlers.push(guarded);
            self.fences.push(self.loops.len());
        }
        let before = self.known.clone();
        let wrote = self.wrote.len();
        if !clauses.is_empty() {
            self.handlers.push(caught);
        }
        let mut falls = self.body(&args[0])?;
        if !clauses.is_empty() {
            self.handlers.pop();
        }
        if let Some(other) = other
            && falls
        {
            falls = self.body(&other.call()?.1[0])?;
        }
        let fallen = self.fallen(wrote, &before);
        let mut states = Vec::new();
        if falls {
            self.b.jump(end);
            states.push(self.known.clone());
        }
        if !clauses.is_empty() {
            self.b.mark(caught);
            let e = [0, 8, 16].map(|k| self.get_static(at::ERROR + k));
            self.active.push(e);
            for [kinds, name, body] in clauses.iter().map(|c| [&c[0], &c[1], &c[2]]) {
                self.known.clone_from(&fallen);
                let (take, next) = (self.b.label(), self.b.label());
                let names = match kinds.call() {
                    Ok(("tuple", names)) => names,
                    _ => std::slice::from_ref(kinds),
                };
                for k in names {
                    let id = k.atom().unwrap_or("");
                    let id = if id == "_" { "BaseException" } else { id };
                    let Some(general) = self.kind(id) else {
                        let text = format!("unknown exception '{id}'");
                        return Err(k.span.err("E_NAME", text));
                    };
                    if general <= 2 {
                        if general == 2 && self.leaves {
                            let exit = self.kind("SystemExit").unwrap() as u64;
                            self.b.branch(Bin::Eq, U64, e[0], Src::K(exit), true, next);
                        }
                        self.b.jump(take);
                        continue;
                    }
                    for kind in 1..self.kinds.len() {
                        if self.covers(general, kind) {
                            let k = Src::K(kind as u64);
                            self.b.branch(Bin::Eq, U64, e[0], k, true, take);
                        }
                    }
                }
                self.b.jump(next);
                self.b.mark(take);
                self.set_static(at::ERROR, Src::K(0));
                if !name.is("_") {
                    self.assign(name, &Value::new(T::Str, &e[1..]))?;
                }
                if self.body(body)? {
                    falls = true;
                    states.push(self.known.clone());
                    self.b.jump(end);
                }
                self.b.mark(next);
            }
            self.active.pop();
            self.forward();
        }
        self.known = self.fallen(wrote, &before);
        if let Some(last) = last {
            self.handlers.pop();
            self.fences.pop();
            self.b.mark(guarded);
            let e = [0, 8, 16].map(|k| self.get_static(at::ERROR + k));
            let last = &last.call()?.1[0];
            self.set_static(at::ERROR, Src::K(0));
            let known = self.known.clone();
            if self.body(last)? {
                self.set_error(e);
                self.forward();
            }
            self.known = known;
            self.b.mark(end);
            self.meet(states);
            return Ok(self.body(last)? && falls);
        }
        self.b.mark(end);
        self.meet(states);
        Ok(falls)
    }
    /// What all paths to this place have assigned.
    fn meet(&mut self, states: Vec<State>) {
        if let Some(all) = states.into_iter().reduce(|a, b| a.meet(&b)) {
            self.known = all;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_function_of_the_library_reads() {
        let all = Shelved::all(PRELUDE);
        assert_eq!(all.len(), PRELUDE.matches("\ndef ").count());
        for (name, f) in &all {
            let (op, def) = f.node().call().unwrap();
            assert!(op == "def" && def[0].is(name), "{name}");
            assert_eq!(f.nodes.get().unwrap().len(), 1, "{name}");
        }
    }
}
