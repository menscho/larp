//! Translate checked source into the register form. What a target does not
//! have returns Unsupported and never a guess.
use super::*;
mod objects;
pub use objects::Heap;
mod parallel;
pub mod system;
mod ui;
use crate::memory::HashMap;
use crate::{
    program::Goal,
    records::{Records, Shape},
    storage::{ALIGN, Lifetimes},
    syntax::{Form, Node},
};

pub struct Unsupported {
    pub op: String,
    pub at: u32,
}
impl Unsupported {
    #[cold]
    #[inline(never)]
    pub fn error(&self, code: &'static str) -> crate::syntax::Error {
        let at = crate::syntax::Span {
            start: self.at,
            end: self.at,
        };
        at.err(code, format!("no support for {} here", self.op))
    }
}
type R<T> = std::result::Result<T, Unsupported>;

/// One scalar, or the parts of a named value. `live` marks a direct read of a
/// mutable variable, which must be copied before anything can assign to it.
#[derive(Clone)]
struct Val {
    ty: Ty,
    one: Src,
    rest: Vec<Src>,
    live: bool,
}
impl Val {
    #[inline(never)]
    fn new(ty: Ty, one: Src) -> Self {
        Self {
            ty,
            one,
            rest: Vec::new(),
            live: false,
        }
    }
    #[inline(never)]
    fn unit() -> Self {
        Self::new(Ty::Unit, Src::K(0))
    }
    fn parts(&self) -> impl Iterator<Item = Src> + '_ {
        std::iter::once(self.one).chain(self.rest.iter().copied())
    }
    fn part(&self, i: usize) -> Src {
        if i == 0 { self.one } else { self.rest[i - 1] }
    }
}

#[derive(Clone, Copy)]
struct View {
    ty: Ty,
    base: Src,
    len: Src,
}

#[derive(Clone)]
enum Local {
    Val(Val, bool),
    Buf(View),
    List(List),
    /// The address of a dict, and whether it can be one that grows.
    Dict(Src, bool),
    Map(Src, Src, Ty),
}

/// Elements that never move, and the address of their number and its limit.
#[derive(Clone, Copy)]
struct List {
    ty: Ty,
    base: Src,
    head: Src,
}

#[derive(Clone, Copy)]
enum Held {
    Object(Ty, Src),
    List(List),
}

/// A variable, an element or a field of one.
enum Place {
    Regs(Vec<Reg>),
    Memory(Src, u64),
}

/// Stands for the storage offset of the address of growing memory.
const WORD: u32 = u32::MAX;

/// Something to print or append.
enum Item {
    Text(Vec<u8>),
    View(View),
    Value(Val),
    Fixed(Src, u64),
}

struct Loop {
    stop: u32,
    next: u32,
    held: usize,
}

/// The items of a loop header, opened by `source`.
struct Each {
    local: Local,
    next: u32,
    stop: u32,
    /// The counter, its limit and the first instruction of the body.
    range: Option<(Reg, Src, u32)>,
}

/// The instance of a generic function behind a caller and a position.
pub type Picks = HashMap<(usize, u32), usize>;

pub struct Builder<'a> {
    functions: &'a [Function<'a>],
    symbols: &'a HashMap<&'a str, usize>,
    picks: &'a Picks,
    records: &'a Records,
    m: Module,
    params: Vec<Option<Vec<Reg>>>,
    // The deepest call below each function decides which storage it can share.
    depth: Vec<u32>,
    pools: Vec<u32>,
    /// Functions that can call each other keep storage for every activation.
    groups: Vec<u32>,
    /// What the function adds to every offset in its storage, once needed.
    frame: Option<Reg>,
    framed: bool,
    frames: Vec<(usize, u32, u64)>,
    /// Recursive functions that a thread enters at the first level.
    /// Functions that the program does not name, behind all others.
    outlined: Vec<Func>,
    level: Src,
    ops: Vec<Op>,
    labels: Vec<u32>,
    scopes: Vec<HashMap<&'a str, Local>>,
    heap: Heap,
    sizes: Vec<u64>,
    held: Vec<Held>,
    loops: Vec<Loop>,
    active: u32,
    peak: u32,
    panel: Option<ui::Panel<'a>>,
    native: bool,
    once: bool,
    index: usize,
}

/// Instructions that find the storage of one activation.
const PROLOGUE: usize = 5;
/// The most bytes of fixed storage.
const LIMIT: u64 = 1 << 30;

fn writes(n: &Node) -> bool {
    let Form::List(items) = &n.form else {
        return false;
    };
    let stores = |h: &Node| matches!(&h.form, Form::Atom(s) if *s == "set" || update(s).is_some());
    items.first().is_some_and(stores) || items.iter().any(writes)
}

fn short(n: &Node, left: &mut u32) -> bool {
    *left = left.saturating_sub(1);
    *left > 0
        && match &n.form {
            Form::List(v) => v.iter().all(|n| short(n, left)),
            _ => true,
        }
}

#[inline(never)]
pub fn build<'a>(
    functions: &'a [Function<'a>],
    (symbols, picks): (&'a HashMap<&'a str, usize>, &'a Picks),
    records: &'a Records,
    (live, heap): (&[bool], Heap),
    level: impl Fn(usize) -> (usize, u32),
    roots: &[usize],
    goal: Goal,
) -> R<Module> {
    let mut b = Builder {
        functions,
        symbols,
        picks,
        records,
        m: Module::default(),
        params: vec![None; functions.len()],
        depth: (0..functions.len()).map(|i| level(i).0 as u32).collect(),
        pools: Vec::new(),
        groups: (0..functions.len()).map(|i| level(i).1).collect(),
        frame: None,
        framed: false,
        frames: Vec::new(),
        outlined: Vec::new(),
        level: Src::K(0),
        ops: Vec::new(),
        labels: Vec::new(),
        scopes: Vec::new(),
        heap,
        sizes: Vec::new(),
        held: Vec::new(),
        loops: Vec::new(),
        active: 0,
        peak: 0,
        panel: None,
        native: !matches!(goal, Goal::Run(_) | Goal::Probe),
        once: false,
        index: 0,
    };
    if b.heap.bytes != 0 {
        b.area(b.heap.bytes, 1, 0)?;
    }
    for (i, live) in live.iter().enumerate() {
        let declared = functions[i].native.is_some();
        if *live && declared {
            b.declared(i);
        }
        let f = match (*live && !declared).then(|| b.function(i)) {
            Some(Err(_)) if goal == Goal::Probe => b.stub(i),
            Some(f) => f?,
            None => Func::default(),
        };
        b.m.funcs.push(f);
    }
    b.destructors();
    b.m.funcs.append(&mut b.outlined);
    match (goal, roots) {
        (Goal::Build, [main]) => b.m.entry = *main as u32,
        (Goal::Test | Goal::Run(_), _) => b.entry(roots, goal != Goal::Run(false)),
        _ => {}
    }
    b.settle()?;
    Ok(b.m)
}

impl<'a> Builder<'a> {
    #[cold]
    #[inline(never)]
    fn no<T>(&self, op: impl Into<String>, n: &Node) -> R<T> {
        Err(Unsupported {
            op: op.into(),
            at: n.span.start,
        })
    }

    // Registers, labels and instructions.
    #[inline(never)]
    fn reg(&mut self, ty: Ty) -> Reg {
        self.m.regs.push(ty);
        self.m.regs.len() as u32 - 1
    }
    #[inline(never)]
    fn label(&mut self) -> u32 {
        self.labels.push(u32::MAX);
        self.labels.len() as u32 - 1
    }
    #[inline(never)]
    fn mark(&mut self, l: u32) {
        self.labels[l as usize] = self.ops.len() as u32;
    }
    fn trap(&mut self, code: &str, at: u32) -> u32 {
        let text = match self.functions[self.index].module {
            Some(m) => format!("{code}@{m}:{at}"),
            None => format!("{code}@{at}"),
        };
        self.fault(text)
    }
    fn fault(&mut self, text: String) -> u32 {
        // One source position often has two guards in a row.
        if self.m.traps.last() != Some(&text) {
            self.m.traps.push(text);
        }
        self.m.traps.len() as u32 - 1
    }
    #[inline(never)]
    fn set(&mut self, d: Reg, s: Src) {
        self.ops.push(Op::Set { d, s });
    }
    #[inline(never)]
    fn jump(&mut self, to: u32) {
        self.ops.push(Op::Jump { to });
    }
    fn branch(&mut self, op: Bin, ty: Ty, a: Src, b: Src, when: bool, to: u32) {
        if let (Src::K(x), Src::K(y)) = (a, b) {
            if (bin(op, ty, x, y) != 0) == when {
                self.jump(to);
            }
            return;
        }
        self.ops.push(Op::Branch {
            op,
            ty,
            a,
            b,
            when,
            to,
        });
    }
    fn guard(&mut self, op: Bin, ty: Ty, a: Src, b: Src, code: &str, at: u32) {
        if let (Src::K(x), Src::K(y)) = (a, b)
            && bin(op, ty, x, y) != 0
        {
            return;
        }
        let trap = self.trap(code, at);
        self.ops.push(Op::Guard { op, ty, a, b, trap });
    }
    fn bin(&mut self, op: Bin, ty: Ty, a: Src, b: Src) -> Src {
        if let (Src::K(x), Src::K(y)) = (a, b) {
            return Src::K(bin(op, ty, x, y));
        }
        if b == Src::K(0) && ty == U64 && matches!(op, Bin::Add | Bin::Sub) {
            return a;
        }
        if a == Src::K(0) && ty == U64 && op == Bin::Add {
            return b;
        }
        let d = self.reg(if op.compares() { Ty::Bool } else { ty });
        self.ops.push(Op::Bin { op, ty, d, a, b });
        Src::R(d)
    }
    #[inline(never)]
    fn load(&mut self, ty: Ty, base: Src, i: Src) -> Src {
        let d = self.reg(ty);
        self.ops.push(Op::Load { ty, d, base, i });
        Src::R(d)
    }
    #[inline(never)]
    fn store(&mut self, ty: Ty, base: Src, i: Src, v: Src) {
        self.ops.push(Op::Store { ty, base, i, v });
    }
    #[inline(never)]
    fn host<const N: usize>(&mut self, h: Host, args: &[Src], types: [Ty; N]) -> [Src; N] {
        let d = types.map(|t| self.reg(t));
        self.ops.push(Op::Host {
            h,
            args: args.into(),
            d: d.into(),
        });
        d.map(Src::R)
    }
    fn data(&mut self, bytes: &[u8]) -> u32 {
        let at = self.m.data.len() as u32;
        self.m.data.extend_from_slice(bytes);
        at
    }
    #[inline(never)]
    fn text(&mut self, bytes: &[u8]) -> View {
        let at = self.data(bytes);
        let d = self.reg(U64);
        self.ops.push(Op::Addr { d, at, data: true });
        View {
            ty: Ty::U(8),
            base: Src::R(d),
            len: Src::K(bytes.len() as u64),
        }
    }
    fn output(&mut self, fd: u64, bytes: &[u8]) {
        let t = self.text(bytes);
        self.host(Host::Write, &[Src::K(fd), t.base, t.len], []);
    }
    fn storage(&mut self, bytes: u64, zero: bool, n: &Node) -> R<Src> {
        self.storage_at(self.active.next_multiple_of(ALIGN), bytes, zero, n)
    }
    /// Storage that a later buffer of the same sequence may take over.
    fn planned(
        &mut self,
        plan: Option<&mut Lifetimes>,
        bytes: u64,
        zero: bool,
        id: &Node,
    ) -> R<Src> {
        match (plan, id.atom()) {
            (Some(plan), Ok(name)) if bytes <= LIMIT => {
                let at = plan.allocate(name, bytes as u32, self.active);
                self.storage_at(at, bytes, zero, id)
            }
            _ => self.storage(bytes, zero, id),
        }
    }
    fn storage_at(&mut self, at: u32, bytes: u64, zero: bool, n: &Node) -> R<Src> {
        let end = u64::from(at) + bytes;
        if end > LIMIT {
            return self.no("more than 1 GiB of storage", n);
        }
        let fresh = self.once && self.loops.is_empty() && at >= self.peak;
        self.active = self.active.max(end as u32);
        self.peak = self.peak.max(self.active);
        let d = self.reg(U64);
        if let Some(frame) = self.frame {
            self.framed = true;
            let (a, b) = (Src::R(frame), Src::K(at.into()));
            self.ops.push(Op::Bin {
                op: Bin::Add,
                ty: U64,
                d,
                a,
                b,
            });
        } else {
            self.ops.push(Op::Addr { d, at, data: false });
        }
        if zero && !fresh {
            self.host(Host::Zero, &[Src::R(d), Src::K(bytes)], []);
        }
        Ok(Src::R(d))
    }

    // Values.
    fn types(&self, t: Ty) -> Vec<Ty> {
        self.records.layout(t).0.into_iter().map(|p| p.0).collect()
    }
    /// Read a value from the element `k` after `base`.
    fn take(&mut self, ty: Ty, base: Src, k: Src) -> Val {
        if !matches!(ty, Ty::Named(_)) {
            let word = if matches!(ty, Ty::Shared(_)) { U64 } else { ty };
            return Val::new(ty, self.load(word, base, k));
        }
        let at = self.element(ty, base, k);
        self.fetch(ty, at, 0)
    }
    fn give(&mut self, ty: Ty, base: Src, k: Src, v: &Val) {
        if !matches!(ty, Ty::Named(_)) {
            let word = if matches!(ty, Ty::Shared(_)) { U64 } else { ty };
            return self.store(word, base, k, v.one);
        }
        let at = self.element(ty, base, k);
        self.keep(at, 0, v);
    }
    fn fetch(&mut self, ty: Ty, base: Src, from: u64) -> Val {
        let parts: Vec<_> = (self.records.layout(ty).0.iter())
            .map(|(t, at)| self.load(*t, base, Src::K((from + at) / size(*t))))
            .collect();
        self.value(ty, &parts)
    }
    fn keep(&mut self, base: Src, from: u64, v: &Val) {
        for ((t, at), s) in self.records.layout(v.ty).0.iter().zip(v.parts()) {
            self.store(*t, base, Src::K((from + at) / size(*t)), s);
        }
    }
    #[inline(never)]
    fn element(&mut self, ty: Ty, base: Src, k: Src) -> Src {
        let skip = self.bin(Bin::Mul, U64, k, Src::K(self.records.layout(ty).1));
        self.bin(Bin::Add, U64, base, skip)
    }
    #[inline(never)]
    fn value(&self, ty: Ty, parts: &[Src]) -> Val {
        Val {
            ty,
            one: parts.first().copied().unwrap_or(Src::K(0)),
            rest: parts.get(1..).unwrap_or_default().to_vec(),
            live: false,
        }
    }
    fn fresh(&mut self, t: Ty) -> Vec<Reg> {
        if t == Ty::Unit {
            return Vec::new();
        }
        self.types(t).into_iter().map(|t| self.reg(t)).collect()
    }
    #[inline(never)]
    fn assign(&mut self, regs: &[Reg], v: &Val) {
        for (d, s) in regs.iter().zip(v.parts()) {
            self.set(*d, s);
        }
    }
    fn copy(&mut self, v: &Val) -> Val {
        let regs = self.fresh(v.ty);
        self.assign(&regs, v);
        let parts: Vec<_> = regs.into_iter().map(Src::R).collect();
        self.value(v.ty, &parts)
    }
    /// Keep a value across the evaluation of `later`.
    #[inline(never)]
    fn pin(&mut self, v: Val, later: &[Node]) -> Val {
        if v.live && later.iter().any(writes) {
            self.copy(&v)
        } else {
            v
        }
    }
    #[inline(never)]
    fn user(&self, op: &str) -> bool {
        self.symbols.contains_key(op)
    }
    fn leaves(&self, n: &Node) -> bool {
        leaves(n, &|op: &str| self.user(op))
    }
    #[inline(never)]
    fn lookup(&self, name: &str) -> Option<&Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }
    #[inline(never)]
    fn bind(&mut self, id: &'a Node<'a>, local: Local) -> R<()> {
        let Ok(name) = id.name() else {
            return self.no("name", id);
        };
        if name != "_" {
            self.scopes.last_mut().unwrap().insert(name, local);
        }
        Ok(())
    }

    // Functions.
    fn signature(&mut self, i: usize) -> Vec<Reg> {
        if let Some(p) = &self.params[i] {
            return p.clone();
        }
        let mut regs = Vec::new();
        for p in &self.functions[i].params {
            match p.mode {
                Mode::Value | Mode::Look => regs.extend(self.fresh(p.ty)),
                Mode::Dict => regs.push(self.reg(U64)),
                _ => regs.extend([self.reg(U64), self.reg(U64)]),
            }
        }
        if self.groups[i] != 0 {
            regs.push(self.reg(U64));
        }
        self.params[i] = Some(regs.clone());
        regs
    }
    /// Where this activation keeps its storage. `settle` fills in the sizes.
    fn prologue(&mut self) {
        let [word, base, skip, first, frame] = [U64; 5].map(|t| self.reg(t));
        self.ops.push(Op::Addr {
            d: word,
            at: 0,
            data: false,
        });
        self.ops.push(Op::Load {
            ty: U64,
            d: base,
            base: Src::R(word),
            i: Src::K(0),
        });
        for (op, d, a, b) in [
            (Bin::Mul, skip, self.level, Src::K(0)),
            (Bin::Add, first, Src::R(base), Src::K(0)),
            (Bin::Add, frame, Src::R(first), Src::R(skip)),
        ] {
            self.ops.push(Op::Bin {
                op,
                ty: U64,
                d,
                a,
                b,
            });
        }
        self.frame = Some(frame);
        self.framed = false;
    }
    fn function(&mut self, i: usize) -> R<Func> {
        let f = &self.functions[i];
        let params = self.signature(i);
        let mut scope = HashMap::default();
        let mut at = params.iter().map(|r| Src::R(*r));
        for p in &f.params {
            let n = match p.mode {
                Mode::Value | Mode::Look => self.types(p.ty).len(),
                Mode::Dict => 1,
                _ => 2,
            };
            let parts: Vec<_> = at.by_ref().take(n).collect();
            let (ty, base) = (p.ty, parts[0]);
            let local = match p.mode {
                Mode::Value | Mode::Look => Local::Val(self.value(ty, &parts), false),
                Mode::Dict => Local::Dict(base, true),
                Mode::Map => Local::Map(base, parts[1], ty),
                Mode::List | Mode::Items => Local::List(List {
                    ty,
                    base,
                    head: parts[1],
                }),
                _ => Local::Buf(View {
                    ty,
                    base,
                    len: parts[1],
                }),
            };
            scope.insert(p.name, local);
        }
        self.scopes = vec![scope];
        self.once = !f.test && f.name == "main";
        self.index = i;
        (self.active, self.peak) = (0, 0);
        self.frame = None;
        let group = self.groups[i];
        if group != 0 {
            self.level = Src::R(*params.last().unwrap());
            self.prologue();
        }
        let ret = if f.script { Ty::Unit } else { f.ret };
        let v = self.sequence(&f.body, Some(ret))?;
        let v = if f.script {
            vec![Src::K(0)]
        } else {
            self.returned(&v)
        };
        self.ops.push(Op::Ret { v: v.into() });
        if group == 0 {
            let depth = self.depth[i] as usize;
            if self.pools.len() <= depth {
                self.pools.resize(depth + 1, 0);
            }
            self.pools[depth] = self.pools[depth].max(self.peak);
        } else if self.framed {
            let n = u64::from(self.peak.next_multiple_of(ALIGN));
            self.frames.push((i, group, n));
        } else {
            self.ops.drain(..PROLOGUE);
            self.labels.iter_mut().for_each(|l| *l -= PROLOGUE as u32);
        }
        Ok(Func {
            ops: self.finish(),
            params,
            group,
            returns: if f.script {
                vec![I32]
            } else if f.ret == Ty::Unit {
                vec![]
            } else {
                self.types(f.ret)
            },
        })
    }
    fn outlined(&mut self, f: Func) -> u32 {
        self.outlined.push(f);
        (self.functions.len() + self.outlined.len() - 1) as u32
    }
    /// Enter a recursive function with the parameters of its caller.
    fn first(&mut self, j: usize) -> Func {
        let params: Vec<_> = (self.functions[j].params.iter())
            .flat_map(|p| self.types(p.ty))
            .collect();
        let params: Vec<_> = params.into_iter().map(|t| self.reg(t)).collect();
        let args = params.iter().map(|r| Src::R(*r)).chain([Src::K(0)]);
        let d = self.fresh(self.functions[j].ret);
        let v: Vec<_> = d.iter().map(|r| Src::R(*r)).collect();
        let call = Op::Call {
            f: j as u32,
            args: args.collect(),
            d: d.into(),
        };
        Func {
            ops: vec![call, Op::Ret { v: v.into() }],
            params,
            returns: self.types(self.functions[j].ret),
            group: 0,
        }
    }
    /// A function that says it could not be built, when others still can.
    fn stub(&mut self, i: usize) -> Func {
        self.m.traps.push("unsupported@0".into());
        self.labels.clear();
        self.scopes.clear();
        self.held.clear();
        self.loops.clear();
        self.ops.clear();
        let trap = self.m.traps.len() as u32 - 1;
        Func {
            ops: vec![Op::Trap { trap }],
            params: self.signature(i),
            group: self.groups[i],
            returns: Vec::new(),
        }
    }
    fn returned(&self, v: &Val) -> Vec<Src> {
        if v.ty == Ty::Unit {
            Vec::new()
        } else {
            v.parts().collect()
        }
    }
    /// Replace labels with instruction indices.
    fn finish(&mut self) -> Vec<Op> {
        let labels = std::mem::take(&mut self.labels);
        let mut ops = std::mem::take(&mut self.ops);
        for op in &mut ops {
            if let Op::Jump { to } | Op::Branch { to, .. } = op {
                *to = labels[*to as usize];
            }
        }
        ops
    }
    fn entry(&mut self, roots: &[usize], testing: bool) {
        for &i in roots {
            if testing {
                let name = format!("{}\n", self.functions[i].name);
                self.output(1, name.as_bytes());
            }
            let d = self.reg(if testing { Ty::Bool } else { I32 });
            self.ops.push(Op::Call {
                f: i as u32,
                args: [].into(),
                d: [d].into(),
            });
            if testing {
                let next = self.label();
                self.branch(Bin::Ne, Ty::Bool, Src::R(d), Src::K(0), true, next);
                self.ops.push(Op::Ret {
                    v: [Src::K(1)].into(),
                });
                self.mark(next);
            } else {
                self.ops.push(Op::Ret {
                    v: [Src::R(d)].into(),
                });
            }
        }
        self.ops.push(Op::Ret {
            v: [Src::K(0)].into(),
        });
        let ops = self.finish();
        self.m.entry = self.m.funcs.len() as u32;
        self.m.funcs.push(Func {
            ops,
            params: Vec::new(),
            group: 0,
            returns: vec![I32],
        });
    }
    /// Reserve equal regions of growing memory.
    fn area(&mut self, size: u64, count: u64, n: u32) -> R<u64> {
        let shift = size.max(4096).next_power_of_two().ilog2();
        let start = self.m.arena().next_multiple_of(1 << shift.min(16));
        let area = Area {
            start,
            shift,
            frame: 0,
            count,
        };
        if area.end() > ARENA {
            return Err(Unsupported {
                op: "more than 64 TiB of address space".into(),
                at: n,
            });
        }
        self.m.areas.push(area);
        Ok(start)
    }
    /// The address of regions, one after the other, that this declaration
    /// has to itself. In a recursive function every level has its own.
    fn grown(&mut self, sizes: &[u64], n: &Node) -> R<Src> {
        let recursive = self.groups[self.index] != 0;
        let count = if recursive { NEST } else { 1 };
        let mut start = u64::MAX;
        for size in sizes {
            start = self.area(*size, count, n.span.start)?.min(start);
        }
        let word = self.reg(U64);
        self.ops.push(Op::Addr {
            d: word,
            at: WORD,
            data: false,
        });
        let base = self.load(U64, Src::R(word), Src::K(0));
        let base = self.bin(Bin::Add, U64, base, Src::K(start));
        if !recursive {
            return Ok(base);
        }
        let skip = self.bin(Bin::Mul, U64, self.level, Src::K(region(sizes[0])));
        Ok(self.bin(Bin::Add, U64, base, skip))
    }
    /// Functions at the same depth cannot call each other and share storage.
    fn settle(&mut self) -> R<()> {
        let frames = std::mem::take(&mut self.frames);
        let mut groups: Vec<u32> = frames.iter().map(|f| f.1).collect();
        groups.sort_unstable();
        groups.dedup();
        for group in groups {
            let mine = frames.iter().filter(|f| f.1 == group);
            let size = mine.clone().map(|f| f.2).max().unwrap();
            let start = self.area(size * NEST, 1, 0)?;
            self.m.areas.last_mut().unwrap().frame = size as u32;
            for (i, ..) in mine {
                for (k, v) in [(2, size), (3, start)] {
                    let Op::Bin { b, .. } = &mut self.m.funcs[*i].ops[k] else {
                        unreachable!()
                    };
                    *b = Src::K(v);
                }
            }
        }
        if !self.m.areas.is_empty() {
            self.m.storage = 8;
            if !self.sizes.is_empty() {
                self.m.heap_state = 8 * (1 + self.sizes.len() as u32);
                self.m.storage += self.m.heap_state;
            }
        }
        let mut base = Vec::new();
        for n in &self.pools {
            let start = self.m.storage.next_multiple_of(ALIGN);
            base.push(start);
            if *n != 0 {
                self.m.storage = start + n;
            }
        }
        if u64::from(self.m.storage) > LIMIT {
            return Err(Unsupported {
                op: "more than 1 GiB of storage".into(),
                at: 0,
            });
        }
        for (i, f) in self.m.funcs.iter_mut().enumerate() {
            let depth = self.depth.get(i).filter(|_| f.group == 0);
            let shift = depth.and_then(|d| base.get(*d as usize)).unwrap_or(&0);
            for op in &mut f.ops {
                if let Op::Addr {
                    at, data: false, ..
                } = op
                {
                    *at = if *at == WORD { 0 } else { *at + shift };
                }
            }
        }
        Ok(())
    }

    // Statements.
    fn sequence(&mut self, nodes: &'a [Node<'a>], want: Option<Ty>) -> R<Val> {
        self.scopes.push(HashMap::default());
        let held = self.held.len();
        let saved = self.active;
        // Only a second buffer can use what the first one leaves.
        let fixed = |n: &Node| matches!(n.call(), Ok(("buf", _) | ("dict", [_, _, ..])));
        let first = nodes.iter().position(fixed);
        let mut plan = first
            .filter(|i| nodes[i + 1..].iter().any(fixed))
            .map(|i| Lifetimes::new(nodes, i));
        let mut last = Val::unit();
        let mut moved = None;
        for (i, n) in nodes.iter().enumerate() {
            let end = i + 1 == nodes.len();
            if end && let Some((v, slot)) = self.transfer(n, held) {
                last = v;
                moved = Some(slot);
                break;
            }
            last = match n.call() {
                Ok((
                    "let",
                    [
                        id,
                        Node {
                            form: Form::Text(s),
                            ..
                        },
                    ],
                )) => {
                    let v = self.text(s.as_bytes());
                    self.bind(id, Local::Buf(v))?;
                    Val::unit()
                }
                Ok(("let", [id, init])) if init.list().is_ok() && self.is_view(init) => {
                    let v = self.buffer(init)?;
                    self.bind(id, Local::Buf(v))?;
                    Val::unit()
                }
                Ok(("let", [id, init])) if let Some(v) = self.fixed_owner(init) => {
                    // This alias cannot outlive or replace its owner.
                    self.bind(id, Local::Val(v.clone(), false))?;
                    Val::unit()
                }
                Ok(("let" | "var", [id, init]))
                    if let Ok((head @ ("box" | "shared"), [x])) = init.call()
                        && !self.user(head)
                        && !self.user("field")
                        && !id.is("_")
                        && objects::fields_only(&nodes[i + 1..], id.atom().unwrap(), &mut 512) =>
                {
                    let v = self.expr(x, None)?;
                    let v = self.copy(&v);
                    self.keep_alive(&v);
                    self.bind(id, Local::Val(v, true))?;
                    Val::unit()
                }
                Ok((op @ ("let" | "var"), [id, init])) => {
                    let v = self.expr(init, None)?;
                    let fixed = v.ty.object().is_some()
                        && self.heap.sites.contains_key(&(self.index, init.span.start));
                    let v = if op == "var" || v.live {
                        self.copy(&v)
                    } else {
                        v
                    };
                    if self.records.managed(v.ty) && !fixed {
                        if id.is("_") {
                            self.release_value(&v);
                        } else {
                            self.keep_alive(&v);
                        }
                    }
                    self.bind(id, Local::Val(v, op == "var"))?;
                    Val::unit()
                }
                Ok(("buf", [id, t, count])) => {
                    let (Ok(ty), Some(n)) = (self.records.stored(t), self.constant(count)) else {
                        return self.no("buf", n);
                    };
                    let bytes = n * self.records.layout(ty).1;
                    let base = self.planned(plan.as_mut(), bytes, true, id)?;
                    self.bind(
                        id,
                        Local::Buf(View {
                            ty,
                            base,
                            len: Src::K(n),
                        }),
                    )?;
                    Val::unit()
                }
                Ok(("list", [id, t, rest @ ..])) if !self.user("list") => {
                    let Ok(ty) = self.records.list_item(t) else {
                        return self.no("list", n);
                    };
                    let size = self.records.layout(ty).1;
                    let most = match rest {
                        [limit] => self.constant(limit).unwrap_or(0),
                        _ if self.groups[self.index] != 0 => LOCAL / size,
                        _ => GROWTH / size,
                    };
                    let base = self.grown(&[most * size], n)?;
                    let head = self.storage(16, false, id)?;
                    self.store(U64, head, Src::K(0), Src::K(0));
                    self.store(U64, head, Src::K(1), Src::K(most));
                    let l = List { ty, base, head };
                    if self.records.managed(ty) {
                        self.held.push(Held::List(l));
                    }
                    self.bind(id, Local::List(l))?;
                    Val::unit()
                }
                Ok(("dict", [id, args @ ..])) if !self.user("dict") => {
                    let (value, sizes) = dict_args(args);
                    let Ok(ty) = value.map(|t| self.records.stored(t)).transpose() else {
                        return self.no("dict type", n);
                    };
                    let size = ty.map_or(0, |t| self.records.layout(t).1);
                    let local = if let [count, rest @ ..] = sizes {
                        let Some(keys) = self.constant(count) else {
                            return self.no("dict", n);
                        };
                        let bytes = rest
                            .first()
                            .and_then(|b| self.constant(b))
                            .unwrap_or(16 * keys);
                        let (words, mask) = dict(keys, bytes);
                        let d = self.planned(plan.as_mut(), 8 * words + keys * size, false, id)?;
                        self.host(
                            Host::Dict,
                            &[d, Src::K(keys), Src::K(bytes), Src::K(mask)],
                            [],
                        );
                        if let Some(t) = ty {
                            let values = self.bin(Bin::Add, U64, d, Src::K(8 * words));
                            Local::Map(d, values, t)
                        } else {
                            Local::Dict(d, false)
                        }
                    } else {
                        let d = self.grown(&TABLE, n)?;
                        self.host(Host::Table, &[d], []);
                        if let Some(t) = ty {
                            Local::Map(d, self.grown(&[KEYS * size], n)?, t)
                        } else {
                            Local::Dict(d, true)
                        }
                    };
                    self.bind(id, local)?;
                    Val::unit()
                }
                _ => self.expr(n, if end { want } else { statement(n) })?,
            };
            if let Some(plan) = &mut plan {
                self.active = plan.expire(i, self.active);
            }
        }
        if last.live {
            last = self.copy(&last);
        }
        self.close_scope(held, moved);
        self.active = saved;
        self.scopes.pop();
        Ok(last)
    }
    #[inline(never)]
    fn constant(&self, n: &Node) -> Option<u64> {
        u64::try_from(int_literal(n.atom().ok()?)?).ok()
    }

    // Buffers.
    fn buffer(&mut self, n: &'a Node<'a>) -> R<View> {
        if let Form::Text(s) = &n.form {
            return Ok(self.text(s.as_bytes()));
        }
        if let Ok(("arg", [i])) = n.call()
            && !self.user("arg")
        {
            let k = self.word(i)?;
            let [count] = self.host(Host::ArgCount, &[], [U64]);
            self.guard(Bin::Lt, U64, k, count, "R_BOUNDS", i.span.start);
            let [base, len] = self.host(Host::Arg, &[k], [U64, U64]);
            return Ok(View {
                ty: Ty::U(8),
                base,
                len,
            });
        }
        if let Ok(("slice", [source, lo, hi])) = n.call() {
            let b = self.buffer(source)?;
            let lo = self.expr(lo, Some(U64))?;
            let lo = self.pin(lo, std::slice::from_ref(hi)).one;
            let hi = self.expr(hi, Some(U64))?.one;
            self.guard(Bin::Le, U64, lo, hi, "R_BOUNDS", n.span.start);
            self.guard(Bin::Le, U64, hi, b.len, "R_BOUNDS", n.span.start);
            let len = self.bin(Bin::Sub, U64, hi, lo);
            let base = self.element(b.ty, b.base, lo);
            return Ok(View {
                ty: b.ty,
                base,
                len,
            });
        }
        if let Ok((op @ ("word" | "part"), [a, rest @ ..])) = n.call()
            && !self.user(op)
            && let Some(i) = rest.last()
        {
            let b = self.buffer(a)?;
            let separator = match rest {
                [s, _] => {
                    let s = self.typed(s, Ty::U(8))?;
                    self.pin(s, std::slice::from_ref(i)).one
                }
                _ => Src::K(SPACES),
            };
            let i = self.word(i)?;
            let args = [b.base, b.len, separator, i];
            let [base, len] = self.host(Host::Cut, &args, [U64, U64]);
            return Ok(View {
                ty: Ty::U(8),
                base,
                len,
            });
        }
        if let Ok(("key", [d, i])) = n.call()
            && !self.user("key")
        {
            let (d, any) = self.dict(d)?;
            let k = self.word(i)?;
            let len = self.load(U64, d, Src::K(0));
            self.guard(Bin::Lt, U64, k, len, "R_BOUNDS", i.span.start);
            let h = if any { Host::KeyAny } else { Host::Key };
            let [base, len] = self.host(h, &[d, k], [U64, U64]);
            return Ok(View {
                ty: Ty::U(8),
                base,
                len,
            });
        }
        if choices(n).is_some() {
            let to = [self.reg(U64), self.reg(U64)];
            let end = self.label();
            self.scopes.push(HashMap::default());
            let held = self.held.len();
            let ty = self.choose(n, to, end)?;
            self.scopes.pop();
            self.mark(end);
            self.close_scope(held, None);
            return Ok(View {
                ty,
                base: Src::R(to[0]),
                len: Src::R(to[1]),
            });
        }
        match n.name().ok().and_then(|s| self.lookup(s)) {
            Some(Local::Buf(v)) => Ok(*v),
            Some(&Local::List(List { ty, base, head })) => {
                let len = self.load(U64, head, Src::K(0));
                Ok(View { ty, base, len })
            }
            _ => self.no("buffer", n),
        }
    }
    /// Put the view that a condition selects into two registers.
    fn choose(&mut self, n: &'a Node<'a>, to: [Reg; 2], end: u32) -> R<Ty> {
        let pairs: Vec<(Option<&'a Node<'a>>, &'a Node<'a>)> = match n.call() {
            Ok(("do", [keep, x])) => {
                let Ok((_, [id, init])) = keep.call() else {
                    return self.no("do", n);
                };
                let v = self.expr(init, None)?;
                let v = self.copy(&v);
                self.keep_alive(&v);
                self.bind(id, Local::Val(v, false))?;
                return self.choose(x, to, end);
            }
            Ok(("if", [test, a, b])) => vec![(Some(test), a), (None, b)],
            Ok((_, clauses)) => (clauses.iter())
                .filter_map(|c| c.list().ok())
                .map(|c| ((!c[0].is("else")).then_some(&c[0]), &c[1]))
                .collect(),
            _ => return self.no("buffer", n),
        };
        let mut ty = Ty::U(8);
        for (test, x) in pairs {
            let next = self.label();
            if let Some(test) = test {
                self.when(test, false, next)?;
            }
            if self.leaves(x) {
                self.expr(x, Some(Ty::Unit))?;
            } else {
                let b = self.buffer(x)?;
                ty = b.ty;
                self.set(to[0], b.base);
                self.set(to[1], b.len);
            }
            self.jump(end);
            self.mark(next);
        }
        Ok(ty)
    }
    fn list(&self, n: &Node) -> R<List> {
        match n.name().ok().and_then(|s| self.lookup(s)) {
            Some(Local::List(l)) => Ok(*l),
            _ => self.no("list", n),
        }
    }
    /// Operations that change the length of a list.
    fn resizing(&mut self, op: &str, args: &'a [Node<'a>], n: &Node) -> R<Val> {
        let at = n.span.start;
        let l = self.list(&args[0])?;
        match (op, &args[1..]) {
            ("push", [x]) => {
                let v = self.typed(x, l.ty)?;
                let len = self.room(l, Src::K(1), at);
                self.give(l.ty, l.base, len, &v);
                return Ok(Val::new(U64, len));
            }
            ("pop", []) => {
                let len = self.load(U64, l.head, Src::K(0));
                self.guard(Bin::Ne, U64, len, Src::K(0), "R_BOUNDS", at);
                let last = self.bin(Bin::Sub, U64, len, Src::K(1));
                self.store(U64, l.head, Src::K(0), last);
                return Ok(self.take(l.ty, l.base, last));
            }
            ("clear" | "release", []) => {
                if self.records.managed(l.ty) {
                    self.drop_items(l);
                }
                if op == "release" {
                    let len = self.load(U64, l.head, Src::K(0));
                    let bytes = self.element(l.ty, Src::K(0), len);
                    self.host(Host::Release, &[l.base, bytes], []);
                }
                self.store(U64, l.head, Src::K(0), Src::K(0));
            }
            ("resize", [count]) => {
                let count = self.word(count)?;
                let most = self.load(U64, l.head, Src::K(1));
                self.guard(Bin::Le, U64, count, most, "R_LIST", at);
                let len = self.load(U64, l.head, Src::K(0));
                let done = self.label();
                self.branch(Bin::Gt, U64, count, len, false, done);
                let more = self.bin(Bin::Sub, U64, count, len);
                let bytes = self.element(l.ty, Src::K(0), more);
                let to = self.element(l.ty, l.base, len);
                self.host(Host::Zero, &[to, bytes], []);
                self.mark(done);
                self.store(U64, l.head, Src::K(0), count);
            }
            ("append", items) => self.append(l, items, at)?,
            _ => return self.no(op, n),
        }
        Ok(Val::unit())
    }
    /// Make a list longer and return its old length.
    fn room(&mut self, l: List, more: Src, at: u32) -> Src {
        let len = self.load(U64, l.head, Src::K(0));
        let most = self.load(U64, l.head, Src::K(1));
        let new = self.bin(Bin::Add, U64, len, more);
        self.guard(Bin::Le, U64, new, most, "R_LIST", at);
        self.store(U64, l.head, Src::K(0), new);
        len
    }
    fn append(&mut self, l: List, items: &'a [Node<'a>], at: u32) -> R<()> {
        let mut views = Vec::new();
        if l.ty == Ty::U(8) {
            views = self.items(items)?;
        } else {
            for x in items {
                views.push(Item::View(self.buffer(x)?));
            }
        }
        let saved = self.active;
        let mut scratch = None;
        for (item, x) in views.into_iter().zip(items) {
            let b = match item {
                Item::Text(s) => self.text(&s),
                Item::View(b) => b,
                Item::Value(..) | Item::Fixed(..) => {
                    let base = match scratch {
                        Some(base) => base,
                        None => self.storage(SHOWN, false, x)?,
                    };
                    scratch = Some(base);
                    let [len] = match item {
                        Item::Fixed(v, digits) => {
                            self.host(Host::ShowFixed, &[base, v, Src::K(digits)], [U64])
                        }
                        Item::Value(v) => self.host(Host::Show(v.ty), &[base, v.one], [U64]),
                        _ => unreachable!(),
                    };
                    let ty = l.ty;
                    View { ty, base, len }
                }
            };
            let len = self.room(l, b.len, at);
            let to = self.element(l.ty, l.base, len);
            let bytes = self.element(l.ty, Src::K(0), b.len);
            self.host(Host::Copy, &[b.base, bytes, to], []);
            if self.records.managed(l.ty) {
                self.count_items(l.ty, to, b.len, true);
            }
        }
        self.active = saved;
        Ok(())
    }

    fn is_view(&self, n: &Node) -> bool {
        match (&n.form, n.call()) {
            (Form::Text(_), _) => true,
            (Form::Atom(s), _) => {
                matches!(self.lookup(s), Some(Local::Buf(_) | Local::List(_)))
            }
            (_, Ok((op, _))) => {
                op == "slice"
                    || matches!(op, "arg" | "key" | "word" | "part") && !self.user(op)
                    || choices(n).is_some_and(|v| v.iter().any(|n| self.is_view(n)))
            }
            _ => false,
        }
    }
    fn as_dict(&self, n: &Node) -> Option<(Src, bool)> {
        match self.lookup(n.atom().ok()?)? {
            Local::Dict(d, any) => Some((*d, *any)),
            Local::Map(d, ..) => Some((*d, true)),
            _ => None,
        }
    }
    fn dict(&self, n: &Node) -> R<(Src, bool)> {
        self.as_dict(n).map_or_else(|| self.no("dict", n), Ok)
    }
    /// A key is a view of bytes, or an integer as eight bytes.
    fn slot(&mut self, d: &'a Node<'a>, key: &'a Node<'a>, add: bool) -> R<Val> {
        let (d, any) = self.dict(d)?;
        let key = self.dict_key(key)?;
        let args = [d, key.base, key.len, Src::K(add.into())];
        let h = if any { Host::SlotAny } else { Host::Slot };
        let [at] = self.host(h, &args, [U64]);
        Ok(Val::new(U64, at))
    }
    fn dict_key(&mut self, key: &'a Node<'a>) -> R<View> {
        Ok(if self.is_view(key) {
            self.buffer(key)?
        } else {
            let v = self.expr(key, None)?.one;
            let base = self.storage(8, false, key)?;
            self.store(U64, base, Src::K(0), v);
            View {
                ty: Ty::U(8),
                base,
                len: Src::K(8),
            }
        })
    }

    fn valued(&self, d: &Node) -> R<(Src, Src, Ty)> {
        match d.atom().ok().and_then(|name| self.lookup(name)) {
            Some(Local::Map(base, values, ty)) => Ok((*base, *values, *ty)),
            _ => self.no("dict with values", d),
        }
    }

    // Expressions.
    #[inline(never)]
    fn typed(&mut self, n: &'a Node<'a>, ty: Ty) -> R<Val> {
        let v = self.expr(n, Some(ty))?;
        if v.ty != ty {
            return self.no("type", n);
        }
        Ok(v)
    }
    fn word(&mut self, n: &'a Node<'a>) -> R<Src> {
        Ok(self.typed(n, U64)?.one)
    }
    /// Evaluate a condition straight into control flow.
    fn when(&mut self, n: &'a Node<'a>, sense: bool, to: u32) -> R<()> {
        match n.call() {
            Ok(("not", [x])) if !self.user("not") => return self.when(x, !sense, to),
            Ok((op @ ("and" | "or"), args)) if args.len() > 1 => {
                // `and` leaves early on false, `or` on true.
                let early = op == "or";
                let (last, first) = args.split_last().unwrap();
                let skip = self.label();
                for x in first {
                    self.when(x, early, if sense == early { to } else { skip })?;
                }
                self.when(last, sense, to)?;
                self.mark(skip);
                return Ok(());
            }
            Ok((op, [a, b])) if Bin::parse(op).is_some_and(Bin::compares) => {
                let x = self.left(a, b, None)?;
                let x = self.pin(x, std::slice::from_ref(b));
                let y = self.typed(b, x.ty)?;
                let ty = if matches!(x.ty, Ty::Named(_)) {
                    Ty::U(8)
                } else {
                    x.ty
                };
                self.branch(Bin::parse(op).unwrap(), ty, x.one, y.one, sense, to);
                return Ok(());
            }
            _ => {}
        }
        let v = self.typed(n, Ty::Bool)?;
        self.branch(Bin::Ne, Ty::Bool, v.one, Src::K(0), sense, to);
        Ok(())
    }

    fn expr(&mut self, n: &'a Node<'a>, want: Option<Ty>) -> R<Val> {
        if let Form::Atom(s) = &n.form {
            if *s == "true" || *s == "false" {
                return Ok(Val::new(Ty::Bool, Src::K((*s == "true").into())));
            }
            if is_literal(s) {
                let Ok((ty, bits)) = number(s, want, n.span) else {
                    return self.no("number", n);
                };
                return Ok(Val::new(ty, Src::K(bits)));
            }
            return match self.lookup(s) {
                Some(Local::Val(v, mutable)) => {
                    let mut v = v.clone();
                    v.live = *mutable && !matches!(v.ty, Ty::Box(_));
                    self.retain_value(&v);
                    Ok(v)
                }
                _ => match want.and_then(|t| Some((t, self.records.tag(t, s)?))) {
                    Some((ty, i)) => Ok(Val::new(ty, Src::K(i as u64))),
                    None => self.no(*s, n),
                },
            };
        }
        let Ok((op, args)) = n.call() else {
            return self.no("form", n);
        };
        if let Some(&j) = self.symbols.get(op) {
            let at = n.span.start;
            let j = self.picks.get(&(self.index, at)).copied().unwrap_or(j);
            return self.call(j, args, at);
        }
        match want {
            Some(Ty::Unit) if matches!(op, "copy" | "slot" | "push" | "pop") => {
                let v = self.expr(n, None)?;
                self.release_value(&v);
                return Ok(Val::unit());
            }
            Some(ty) if ty != Ty::Unit && self.leaves(n) => {
                self.expr(n, Some(Ty::Unit))?;
                let parts: Vec<_> = self.fresh(ty).iter().map(|_| Src::K(0)).collect();
                return Ok(self.value(ty, &parts));
            }
            _ => {}
        }
        let at = n.span.start;
        match (op, args) {
            ("do", body) => return self.sequence(body, want),
            ("if", [cond, yes, tail @ ..]) => {
                let (other, end) = (self.label(), self.label());
                self.when(cond, false, other)?;
                let quiet = want == Some(Ty::Unit);
                if let [no] = tail
                    && self.leaves(yes)
                    && !self.leaves(no)
                {
                    self.expr(yes, Some(Ty::Unit))?;
                    self.mark(other);
                    if quiet && idle(no) {
                        return Ok(Val::unit());
                    }
                    return self.expr(no, want);
                }
                if let [no] = tail
                    && quiet
                    && idle(yes) != idle(no)
                {
                    if idle(yes) {
                        self.jump(end);
                        self.mark(other);
                        self.expr(no, want)?;
                    } else {
                        self.expr(yes, want)?;
                        self.mark(other);
                    }
                    self.mark(end);
                    return Ok(Val::unit());
                }
                let a = self.expr(yes, want)?;
                let regs = self.fresh(a.ty);
                self.assign(&regs, &a);
                if let [no] = tail {
                    self.jump(end);
                    self.mark(other);
                    let b = self.typed(no, a.ty)?;
                    self.assign(&regs, &b);
                } else {
                    self.mark(other);
                }
                self.mark(end);
                let parts: Vec<_> = regs.into_iter().map(Src::R).collect();
                return Ok(self.value(a.ty, &parts));
            }
            ("and" | "or" | "not", _) => {
                let (d, end) = (self.reg(Ty::Bool), self.label());
                self.set(d, Src::K(0));
                self.when(n, false, end)?;
                self.set(d, Src::K(1));
                self.mark(end);
                return Ok(Val::new(Ty::Bool, Src::R(d)));
            }
            (_, [a, b, rest @ ..]) if Bin::parse(op).is_some() => {
                let op = Bin::parse(op).unwrap();
                if !rest.is_empty()
                    && (op.compares() || matches!(op, Bin::Div | Bin::Rem | Bin::Shl | Bin::Shr))
                {
                    return self.no("operands", n);
                }
                let mut v = self.binary(op, a, b, want)?;
                for x in rest {
                    v = self.combine(op, v, x)?;
                }
                return Ok(v);
            }
            (_, [a, b, rest @ ..]) if checked(op).is_some() => {
                let base = checked(op).and_then(Bin::parse).unwrap();
                let mut v = self.left(a, b, want)?;
                for x in std::iter::once(b).chain(rest) {
                    v = self.exact(base, v, x)?;
                }
                return Ok(v);
            }
            ("cond", clauses) => return self.cond(clauses, want, n),
            ("return", args) => {
                let f = &self.functions[self.index];
                let mut moved = None;
                let v = match args {
                    [x] if let Some((v, slot)) = self.transfer(x, 0) => {
                        moved = Some(slot);
                        self.returned(&v)
                    }
                    [x] => {
                        let v = self.typed(x, f.ret)?;
                        self.returned(&v)
                    }
                    _ if f.script => vec![Src::K(0)],
                    _ => Vec::new(),
                };
                self.cleanup(0, moved);
                self.ops.push(Op::Ret { v: v.into() });
            }
            ("exit", [x]) => {
                let v = self.typed(x, I32)?.one;
                self.ops.push(Op::Exit { v });
            }
            ("parse", [t, view]) => return self.parse(t, view, n),
            ("sort", [a]) => {
                let b = self.buffer(a)?;
                self.host(Host::Sort(b.ty), &[b.base, b.len], []);
            }
            ("sort", [a, x, y, less]) => self.arrange(a, [x, y], less, n)?,
            (crate::expand::COVERED, _) => {}
            ("arg_count", []) => {
                let [n] = self.host(Host::ArgCount, &[], [U64]);
                return Ok(Val::new(U64, n));
            }
            (_, [place, x])
                if (op == "set" || update(op).is_some())
                    && matches!(place.call(), Ok(("get", [_, _]))) =>
            {
                let [a, i] = place.call().ok().unwrap().1 else {
                    unreachable!()
                };
                let b = self.buffer(a)?;
                let k = self.typed(i, U64)?;
                let k = self.pin(k, std::slice::from_ref(x)).one;
                self.guard(Bin::Lt, U64, k, b.len, "R_BOUNDS", i.span.start);
                let v = match update(op).and_then(Bin::parse) {
                    Some(op) => {
                        let old = self.load(b.ty, b.base, k);
                        self.combine(op, Val::new(b.ty, old), x)?
                    }
                    None => self.typed(x, b.ty)?,
                };
                self.replace(b, k, &v);
            }
            (_, [place, x])
                if (op == "set" || update(op).is_some())
                    && matches!(place.call(), Ok(("field", [_, _]))) =>
            {
                let held = self.held.len();
                let (ty, to) = self.place(place, std::slice::from_ref(x))?;
                let v = match update(op).and_then(Bin::parse) {
                    Some(op) => {
                        let old = self.read_place(ty, &to);
                        self.combine(op, old, x)?
                    }
                    None => self.typed(x, ty)?,
                };
                // The right operand may have replaced the field itself.
                if self.records.managed(ty) {
                    let old = self.read_place(ty, &to);
                    self.release_value(&old);
                }
                match to {
                    Place::Regs(r) => self.assign(&r, &v),
                    Place::Memory(base, at) => self.keep(base, at, &v),
                }
                self.close_scope(held, None);
            }
            ("push" | "pop" | "clear" | "release" | "resize" | "append", [_, ..]) => {
                return self.resizing(op, args, n);
            }
            ("insert", [d, key, x]) => {
                let (base, values, ty) = self.valued(d)?;
                let k = self.dict_key(key)?;
                let v = self.typed(x, ty)?;
                let [i] = self.host(Host::SlotAny, &[base, k.base, k.len, Src::K(1)], [U64]);
                self.guard(Bin::Ne, U64, i, Src::K(u64::MAX), "R_DICT", n.span.start);
                self.give(ty, values, i, &v);
            }
            ("lookup", [d, key, otherwise]) => {
                let (base, values, ty) = self.valued(d)?;
                let i = self.slot(d, key, false)?.one;
                let len = self.load(U64, base, Src::K(0));
                let (missing, end) = (self.label(), self.label());
                let regs = self.fresh(ty);
                self.branch(Bin::Eq, U64, i, len, true, missing);
                let v = self.take(ty, values, i);
                self.assign(&regs, &v);
                self.jump(end);
                self.mark(missing);
                let v = self.typed(otherwise, ty)?;
                self.assign(&regs, &v);
                self.mark(end);
                return Ok(self.value(ty, &regs.into_iter().map(Src::R).collect::<Vec<_>>()));
            }
            ("slot" | "find", [d, key]) if !self.user(op) => {
                let v = self.slot(d, key, op == "slot")?;
                if op == "slot" {
                    let none = Src::K(u64::MAX);
                    self.guard(Bin::Ne, U64, v.one, none, "R_DICT", n.span.start);
                }
                return Ok(v);
            }
            (_, [id, x]) if op == "set" || update(op).is_some() => {
                let Some(Local::Val(v, true)) =
                    id.name().ok().and_then(|s| self.lookup(s)).cloned()
                else {
                    return self.no(op, id);
                };
                let new = match update(op).and_then(Bin::parse) {
                    Some(op) => self.binary(op, id, x, Some(v.ty))?,
                    None => self.typed(x, v.ty)?,
                };
                self.release_value(&v);
                let regs: Vec<_> = v
                    .parts()
                    .map(|s| if let Src::R(r) = s { r } else { unreachable!() })
                    .collect();
                self.assign(&regs, &new);
            }
            ("while", [cond, body @ ..]) => {
                let (next, stop) = (self.label(), self.label());
                self.loops.push(Loop {
                    stop,
                    next,
                    held: self.held.len(),
                });
                // Repeat a short test at the end of the body. Copying a long
                // one could double the code at every level of nesting.
                let mut left = 24;
                if short(cond, &mut left) {
                    let top = self.label();
                    self.when(cond, false, stop)?;
                    self.mark(top);
                    self.sequence(body, Some(Ty::Unit))?;
                    self.mark(next);
                    self.when(cond, true, top)?;
                } else {
                    self.mark(next);
                    self.when(cond, false, stop)?;
                    self.sequence(body, Some(Ty::Unit))?;
                    self.jump(next);
                }
                self.loops.pop();
                self.mark(stop);
            }
            ("for", [id, source, body @ ..]) if self.stream(source) || self.is_view(source) => {
                self.each(id, std::slice::from_ref(source), &mut |b| {
                    b.sequence(body, Some(Ty::Unit)).map(|_| ())
                })?;
            }
            ("for", [id, _, _, body @ ..]) => {
                self.each(id, &args[1..3], &mut |b| {
                    b.sequence(body, Some(Ty::Unit)).map(|_| ())
                })?;
            }
            ("for_u64", [id, a, body @ ..]) => {
                let b = self.buffer(a)?;
                self.guard(Bin::Ne, U64, b.len, Src::K(0), "R_BOUNDS", a.span.start);
                let saved = self.active;
                let e = self.digits(b.base, b.len, None, n)?;
                self.scoped(id, e, &mut |b| b.sequence(body, Some(Ty::Unit)).map(|_| ()))?;
                self.active = saved;
            }
            ("break" | "continue", []) => {
                let Some(l) = self.loops.last() else {
                    return self.no(op, n);
                };
                let to = if op == "break" { l.stop } else { l.next };
                self.cleanup(l.held, None);
                self.jump(to);
            }
            ("assert", [x]) => {
                let good = self.label();
                self.when(x, true, good)?;
                let trap = self.trap("R_ASSERT", at);
                self.ops.push(Op::Trap { trap });
                self.mark(good);
            }
            ("sum", [a]) if !self.stream(a) => {
                let b = self.buffer(a)?;
                return self.total(b);
            }
            ("sum", [a]) => {
                let total = self.reg(U64);
                self.set(total, Src::K(0));
                let e = self.open(std::slice::from_ref(a))?;
                let v = match &e.local {
                    Local::Val(v, _) => v.clone(),
                    Local::Buf(b) => self.total(*b)?,
                    _ => return self.no("sum", a),
                };
                self.add(total, v.one);
                self.close(e);
                let ty = if matches!(v.ty, Ty::I(_)) {
                    Ty::I(64)
                } else {
                    U64
                };
                return Ok(Val::new(ty, Src::R(total)));
            }
            ("count", [id, source @ .., body]) if (1..=2).contains(&source.len()) => {
                let total = self.reg(U64);
                self.set(total, Src::K(0));
                self.each(id, source, &mut |b| {
                    let v = b.typed(body, Ty::Bool)?;
                    b.add(total, v.one);
                    Ok(())
                })?;
                return Ok(Val::new(U64, Src::R(total)));
            }
            ("sum", [id, source @ .., body]) if (1..=2).contains(&source.len()) => {
                // Zero has the same bits for integers and floats.
                let total = self.reg(U64);
                self.set(total, Src::K(0));
                let mut ty = U64;
                self.each(id, source, &mut |b| {
                    let mut v = b.expr(body, None)?;
                    ty = match v.ty {
                        Ty::F(_) => Ty::F(64),
                        Ty::I(_) => Ty::I(64),
                        Ty::U(_) => U64,
                        _ => return b.no("sum", body),
                    };
                    if v.ty == Ty::F(32) {
                        v.one = b.convert(v.ty, ty, v.one);
                    }
                    let a = Src::R(total);
                    b.ops.push(Op::Bin {
                        op: Bin::Add,
                        ty,
                        d: total,
                        a,
                        b: v.one,
                    });
                    Ok(())
                })?;
                self.m.regs[total as usize] = ty;
                return Ok(Val::new(ty, Src::R(total)));
            }
            ("map" | "filter", [id, source, body]) => {
                return self.transform(op == "filter", id, source, body);
            }
            ("len", [a]) if let Some((d, _)) = self.as_dict(a) => {
                return Ok(Val::new(U64, self.load(U64, d, Src::K(0))));
            }
            ("len", [a]) => {
                let b = self.buffer(a)?;
                return Ok(Val::new(U64, b.len));
            }
            ("get", [a, i]) => {
                let b = self.buffer(a)?;
                let k = self.word(i)?;
                self.guard(Bin::Lt, U64, k, b.len, "R_BOUNDS", i.span.start);
                let v = self.take(b.ty, b.base, k);
                self.retain_value(&v);
                return Ok(v);
            }
            ("put", [a, i, x]) => {
                let b = self.buffer(a)?;
                let k = self.typed(i, U64)?;
                let k = self.pin(k, std::slice::from_ref(x)).one;
                self.guard(Bin::Lt, U64, k, b.len, "R_BOUNDS", i.span.start);
                let v = self.typed(x, b.ty)?;
                self.replace(b, k, &v);
            }
            ("count_eq" | "find_eq", [a, x]) => {
                let b = self.buffer(a)?;
                let key = self.typed(x, b.ty)?.one;
                return self.search(op == "count_eq", b, key);
            }
            ("popcnt" | "clz" | "ctz", [x]) => {
                let v = self.expr(x, None)?;
                let op = match op {
                    "popcnt" => Un::Popcnt,
                    "clz" => Un::Clz,
                    _ => Un::Ctz,
                };
                return Ok(self.unary(op, v, U64));
            }
            ("neg" | "bitnot" | "-", [x]) => {
                let v = self.expr(x, want)?;
                let ty = v.ty;
                let op = if op == "bitnot" { Un::Not } else { Un::Neg };
                return Ok(self.unary(op, v, ty));
            }
            ("abs" | "sqrt", [x]) if !self.user(op) => {
                let v = self.expr(x, if op == "sqrt" { root(want) } else { want })?;
                let ty = v.ty;
                let op = if op == "abs" { Un::Abs } else { Un::Sqrt };
                return Ok(self.unary(op, v, ty));
            }
            (_, [x]) if Ty::parse(op).is_some_and(|t| t != Ty::Unit) => {
                return self.cast(Ty::parse(op).unwrap(), x);
            }
            ("read", [a]) => {
                let b = self.buffer(a)?;
                let [n] = self.host(Host::Read, &[b.base, b.len], [U64]);
                return Ok(Val::new(U64, n));
            }
            ("write", [a, tail @ ..]) => {
                let b = self.buffer(a)?;
                let mut n = b.len;
                if let [k] = tail {
                    n = self.word(k)?;
                    self.guard(Bin::Le, U64, n, b.len, "R_BOUNDS", k.span.start);
                }
                self.host(Host::Write, &[Src::K(1), b.base, n], []);
            }
            ("flush", []) => {
                self.host(Host::Flush, &[], []);
            }
            ("print", items) => self.print(1, items)?,
            ("eprint", items) => self.print(2, items)?,
            ("print_hex", [a]) => {
                let b = self.buffer(a)?;
                self.host(Host::Hex, &[b.base, b.len], []);
            }
            ("wipe", [a]) => {
                let b = self.buffer(a)?;
                self.host(Host::Zero, &[b.base, b.len], []);
            }
            ("copy", [a, x]) => {
                let (a, b) = (self.buffer(a)?, self.buffer(x)?);
                let trap = self.fault("R_BOUNDS".into());
                self.ops.push(Op::Guard {
                    op: Bin::Le,
                    ty: U64,
                    a: a.len,
                    b: b.len,
                    trap,
                });
                self.host(Host::Copy, &[a.base, a.len, b.base], []);
                return Ok(Val::new(U64, a.len));
            }
            ("text_eq" | "text_lt", [a, x]) => {
                let (a, b) = (self.buffer(a)?, self.buffer(x)?);
                let h = if op == "text_eq" {
                    Host::Equal
                } else {
                    Host::Less
                };
                let [same] = self.host(h, &[a.base, a.len, b.base, b.len], [Ty::Bool]);
                return Ok(Val::new(Ty::Bool, same));
            }
            ("utf8_len" | "utf8_valid", [a]) => {
                let b = self.buffer(a)?;
                let [n] = self.host(Host::Utf8, &[b.base, b.len], [U64]);
                if op == "utf8_len" {
                    return Ok(Val::new(U64, n));
                }
                let good = self.bin(Bin::Ne, U64, n, Src::K(u64::MAX));
                return Ok(Val::new(Ty::Bool, good));
            }
            ("box" | "shared", [x]) => return self.allocate(op, x, n.span),
            ("unbox", [x]) => {
                let held = self.held.len();
                let (ty, base) = self.borrow(x, &[], None)?;
                let v = self.fetch(ty.object().unwrap(), base, ty.header());
                self.retain_value(&v);
                self.close_scope(held, None);
                return Ok(v);
            }
            ("new" | "field" | "variant" | "ok" | "err" | "is_ok" | "unwrap" | "error", _) => {
                return self.record(op, args, n);
            }
            ("parallel", [count, name, rest @ ..]) => return self.parallel(count, name, rest),
            ("parallel_sum", [name, lo, hi, rest @ ..]) => {
                let count = rest.first().and_then(|x| self.constant(x)).unwrap_or(4);
                return self.parallel_sum(name, lo, hi, count);
            }
            _ if self.native => return self.system(op, args, n),
            _ => return self.no(op, n),
        }
        Ok(Val::unit())
    }

    fn unary(&mut self, op: Un, v: Val, to: Ty) -> Val {
        let one = if let Src::K(a) = v.one {
            Src::K(un(op, v.ty, a))
        } else {
            let d = self.reg(to);
            self.ops.push(Op::Un {
                op,
                ty: v.ty,
                d,
                a: v.one,
            });
            Src::R(d)
        };
        Val::new(to, one)
    }

    fn left(&mut self, a: &'a Node<'a>, b: &'a Node<'a>, want: Option<Ty>) -> R<Val> {
        let want = operand(
            a,
            b,
            want,
            |op| self.user(op),
            |name| match self.lookup(name) {
                Some(Local::Val(v, _)) => Some(v.ty),
                Some(Local::Buf(b)) => Some(b.ty),
                Some(Local::Map(_, _, ty)) => Some(*ty),
                Some(Local::List(l)) => Some(l.ty),
                _ => None,
            },
        );
        self.expr(a, want)
    }
    fn binary(&mut self, op: Bin, a: &'a Node<'a>, b: &'a Node<'a>, want: Option<Ty>) -> R<Val> {
        let x = self.left(a, b, if op.compares() { None } else { want })?;
        self.combine(op, x, b)
    }
    fn combine(&mut self, op: Bin, x: Val, b: &'a Node<'a>) -> R<Val> {
        let x = self.pin(x, std::slice::from_ref(b));
        let y = self.typed(b, x.ty)?.one;
        let named = matches!(x.ty, Ty::Named(_));
        let ty = if named { Ty::U(8) } else { x.ty };
        let at = b.span.start;
        if ty.integer() {
            match op {
                Bin::Div | Bin::Rem => {
                    self.guard(Bin::Ne, ty, y, Src::K(0), "R_ZERO", at);
                    if let Ty::I(bits) = ty {
                        let low = (i64::MIN >> (64 - bits)) as u64;
                        let safe = self.label();
                        let possible = !matches!(y, Src::K(k) if k != u64::MAX)
                            && !matches!(x.one, Src::K(k) if k != low);
                        if possible {
                            self.branch(Bin::Ne, ty, y, Src::K(u64::MAX), true, safe);
                            self.guard(Bin::Ne, ty, x.one, Src::K(low), "R_DIV_OVERFLOW", at);
                        }
                        self.mark(safe);
                    }
                }
                Bin::Shl | Bin::Shr => {
                    self.guard(Bin::Lt, U64, y, Src::K(ty.bits().into()), "R_SHIFT", at);
                }
                _ => {}
            }
        }
        // Do not fold an operation whose guard will certainly trap.
        let out = if op.compares() { Ty::Bool } else { ty };
        let r = self.bin(op, ty, x.one, y);
        Ok(Val::new(if named { Ty::Bool } else { out }, r))
    }

    /// Add, subtract or multiply integers and trap if the result does not fit.
    fn exact(&mut self, op: Bin, x: Val, b: &'a Node<'a>) -> R<Val> {
        const CODE: &str = "R_OVERFLOW";
        let x = self.pin(x, std::slice::from_ref(b));
        let (ty, x) = (x.ty, x.one);
        let y = self.typed(b, ty)?.one;
        let at = b.span.start;
        let signed = matches!(ty, Ty::I(_));
        let bits = ty.bits();
        let r = if op == Bin::Sub && !signed {
            self.guard(Bin::Ge, ty, x, y, CODE, at);
            self.bin(op, ty, x, y)
        } else if op == Bin::Add && !signed {
            let r = self.bin(op, ty, x, y);
            self.guard(Bin::Ge, ty, r, y, CODE, at);
            r
        } else if bits < 64 {
            // Both operands fit a 64-bit register, and so does the result.
            let wide = if signed { I64 } else { U64 };
            let r = self.bin(op, wide, x, y);
            let high = if signed {
                let low = (i64::MIN >> (64 - bits)) as u64;
                self.guard(Bin::Ge, wide, r, Src::K(low), CODE, at);
                !low
            } else {
                u64::MAX >> (64 - bits)
            };
            self.guard(Bin::Le, wide, r, Src::K(high), CODE, at);
            r
        } else if op != Bin::Mul {
            // The sign of the result is wrong exactly on overflow.
            let r = self.bin(op, ty, x, y);
            let (p, q) = if op == Bin::Add { (r, y) } else { (y, x) };
            let first = self.bin(Bin::Xor, ty, x, p);
            let second = self.bin(Bin::Xor, ty, r, q);
            let both = self.bin(Bin::And, ty, first, second);
            self.guard(Bin::Ge, ty, both, Src::K(0), CODE, at);
            r
        } else {
            self.product(ty, x, y, CODE, at)
        };
        Ok(Val::new(ty, r))
    }

    /// A 64-bit product that traps unless it fits.
    fn product(&mut self, ty: Ty, x: Src, y: Src, code: &str, at: u32) -> Src {
        let signed = ty == I64;
        let (x, y) = if matches!(x, Src::K(_)) {
            (y, x)
        } else {
            (x, y)
        };
        if let Src::K(k) = y {
            let limit = |v: i64| Src::K((v / k as i64) as u64);
            match (k, signed) {
                (0, _) => (),
                (_, false) => self.guard(Bin::Le, ty, x, Src::K(u64::MAX / k), code, at),
                (u64::MAX, _) => {
                    self.guard(Bin::Ne, ty, x, Src::K(i64::MIN as u64), code, at);
                }
                _ => {
                    let (low, high) = if k as i64 > 0 {
                        (i64::MIN, i64::MAX)
                    } else {
                        (i64::MAX, i64::MIN)
                    };
                    self.guard(Bin::Ge, ty, x, limit(low), code, at);
                    self.guard(Bin::Le, ty, x, limit(high), code, at);
                }
            }
            return self.bin(Bin::Mul, ty, x, y);
        }
        let r = self.bin(Bin::Mul, ty, x, y);
        let fine = self.label();
        // Small operands are common and need no division.
        let half = Src::K(1 << 31);
        let (p, q) = if signed {
            (
                self.bin(Bin::Add, U64, x, half),
                self.bin(Bin::Add, U64, y, half),
            )
        } else {
            (x, y)
        };
        let both = self.bin(Bin::Or, U64, p, q);
        let high = self.bin(Bin::Shr, U64, both, Src::K(32));
        self.branch(Bin::Eq, U64, high, Src::K(0), true, fine);
        self.branch(Bin::Eq, ty, y, Src::K(0), true, fine);
        if signed {
            let other = self.label();
            self.branch(Bin::Ne, ty, y, Src::K(u64::MAX), true, other);
            self.guard(Bin::Ne, ty, x, Src::K(i64::MIN as u64), code, at);
            self.jump(fine);
            self.mark(other);
            let back = self.bin(Bin::Div, ty, r, y);
            self.guard(Bin::Eq, ty, back, x, code, at);
        } else {
            let most = self.bin(Bin::Div, ty, Src::K(u64::MAX), y);
            self.guard(Bin::Le, ty, x, most, code, at);
        }
        self.mark(fine);
        r
    }

    fn cast(&mut self, to: Ty, x: &'a Node<'a>) -> R<Val> {
        let v = self.expr(x, None)?;
        let from = v.ty;
        let at = x.span.start;
        if let (Ty::F(bits), true) = (from, to.integer()) {
            let signed = matches!(to, Ty::I(_));
            let top = (1u128 << (to.bits() - u8::from(signed))) as f64;
            let low = if signed { -top } else { 0.0 };
            let k = |f: f64| {
                Src::K(if bits == 64 {
                    f.to_bits()
                } else {
                    (f as f32).to_bits().into()
                })
            };
            self.guard(Bin::Ge, from, v.one, k(low), "R_CAST", at);
            self.guard(Bin::Lt, from, v.one, k(top), "R_CAST", at);
        }
        if (from, to) == (Ty::F(64), Ty::F(32)) {
            // Infinity and NaN are representable, other large values are not.
            let fine = self.label();
            let minus = self.unary(Un::Neg, v.clone(), from).one;
            let size = self.bin(Bin::Max, from, v.one, minus);
            let k = |f: f64| Src::K(f.to_bits());
            self.branch(Bin::Le, from, size, k(f32::MAX.into()), true, fine);
            self.branch(Bin::Ne, from, size, size, true, fine);
            self.guard(Bin::Eq, from, size, k(f64::INFINITY), "R_CAST", at);
            self.mark(fine);
        }
        Ok(Val::new(to, self.convert(from, to, v.one)))
    }
    fn convert(&mut self, from: Ty, to: Ty, a: Src) -> Src {
        if let Src::K(a) = a {
            return Src::K(cast(from, to, a));
        }
        let d = self.reg(to);
        self.ops.push(Op::Cast { from, to, d, a });
        Src::R(d)
    }

    /// The place of a library function in `Module::natives`.
    fn declared(&mut self, j: usize) -> u32 {
        let f = &self.functions[j];
        let native = f.native.as_ref().unwrap();
        let float = |p: &Pass| match p {
            Pass::Plain(k) => f.params[*k].mode == Mode::Value && f.params[*k].ty.float(),
            _ => false,
        };
        let args = native.args.iter().take(4).enumerate();
        let new = super::Native {
            symbol: format!("__imp_{}!{}", native.library, native.symbol),
            floats: args.map(|(i, p)| u32::from(float(p)) << i).sum(),
            float: f.ret.float(),
            at: f.module.is_none().then_some(f.span.start),
        };
        // Two declarations can give one function different types.
        let all = &mut self.m.natives;
        let same = |n: &super::Native| {
            n.at.is_none() == new.at.is_none()
                && (&n.symbol, n.floats, n.float) == (&new.symbol, new.floats, new.float)
        };
        let k = all.iter().position(same).unwrap_or(all.len());
        if k == all.len() {
            all.push(new);
        }
        k as u32
    }

    /// Call a function of a library.
    fn native(&mut self, j: usize, args: &'a [Node<'a>]) -> R<Val> {
        let f = &self.functions[j];
        let native = f.native.as_ref().unwrap();
        let null = |a: &Node| a.is("null") && self.lookup("null").is_none();
        let empty: Vec<_> = args.iter().map(null).collect();
        let mut given = Vec::new();
        for (i, (p, a)) in f.params.iter().zip(args).enumerate() {
            let text = native.args.contains(&Pass::Text(i));
            given.push(match &a.form {
                _ if p.mode == Mode::Value => {
                    let v = self.typed(a, p.ty)?;
                    (self.pin(v, &args[i + 1..]).one, Src::K(1))
                }
                _ if empty[i] => (Src::K(0), Src::K(0)),
                Form::Text(s) if text && p.ty == Ty::U(16) => {
                    (self.wide(s), Src::K(s.encode_utf16().count() as u64))
                }
                Form::Text(s) if text => (self.cstr(s), Src::K(s.len() as u64)),
                _ => {
                    let b = self.buffer(a)?;
                    if text {
                        let at = a.span.start;
                        self.guard(Bin::Ne, U64, b.len, Src::K(0), "R_BOUNDS", at);
                        let last = self.bin(Bin::Sub, U64, b.len, Src::K(1));
                        let end = self.load(p.ty, b.base, last);
                        self.guard(Bin::Eq, p.ty, end, Src::K(0), "R_BOUNDS", at);
                    }
                    (b.base, b.len)
                }
            });
        }
        let pass = |p: &Pass| match *p {
            Pass::Plain(k) | Pass::Text(k) => given[k].0,
            Pass::Len(k) => given[k].1,
        };
        let out: Vec<_> = native.args.iter().map(pass).collect();
        let h = Host::Native(self.declared(j));
        Ok(match f.ret {
            Ty::Unit => {
                self.host(h, &out, []);
                Val::unit()
            }
            ty if ty.float() || ty.bits() == 64 => {
                let [v] = self.host(h, &out, [ty]);
                Val::new(ty, v)
            }
            // The library leaves the rest of the register undefined. Windows
            // returns truth as a whole i32.
            ty => {
                let [v] = self.host(h, &out, [I64]);
                let v = if ty == Ty::Bool {
                    let whole = self.convert(I64, I32, v);
                    self.bin(Bin::Ne, I32, whole, Src::K(0))
                } else {
                    self.convert(I64, ty, v)
                };
                Val::new(ty, v)
            }
        })
    }

    /// The values for the parameters of a function.
    fn given(&mut self, j: usize, args: &'a [Node<'a>]) -> R<Vec<Src>> {
        let mut out = Vec::new();
        let params = &self.functions[j].params;
        for (i, (p, a)) in params.iter().zip(args).enumerate() {
            match p.mode {
                Mode::Value if p.ty.object().is_some() => {
                    out.push(self.borrow(a, &args[i + 1..], Some(p.ty))?.1);
                }
                Mode::Value if let Some(v) = self.fixed_owner(a) => out.extend(v.parts()),
                Mode::Value => {
                    let v = self.typed(a, p.ty)?;
                    let v = self.pin(v, &args[i + 1..]);
                    self.keep_alive(&v);
                    out.extend(v.parts());
                }
                Mode::Look => {
                    // A reader gets the address of the fields from any owner.
                    let (ty, base) = self.borrow(a, &args[i + 1..], None)?;
                    out.push(match ty.header() {
                        0 => base,
                        n => self.bin(Bin::Add, U64, base, Src::K(n)),
                    });
                }
                Mode::Dict => out.push(self.dict(a)?.0),
                Mode::Map => {
                    let (base, values, _) = self.valued(a)?;
                    out.extend([base, values]);
                }
                Mode::List | Mode::Items => {
                    let l = self.list(a)?;
                    out.extend([l.base, l.head]);
                }
                _ => {
                    let b = self.buffer(a)?;
                    out.extend([b.base, b.len]);
                }
            }
        }
        Ok(out)
    }
    fn call(&mut self, j: usize, args: &'a [Node<'a>], at: u32) -> R<Val> {
        let f = &self.functions[j];
        if f.native.is_some() {
            return self.native(j, args);
        }
        let held = self.held.len();
        let mut out = self.given(j, args)?;
        self.signature(j);
        let group = self.groups[j];
        if group != 0 && group == self.groups[self.index] {
            let last = Src::K(NEST - 1);
            self.guard(Bin::Ne, U64, self.level, last, "R_STACK", at);
            out.push(self.bin(Bin::Add, U64, self.level, Src::K(1)));
        } else if group != 0 {
            out.push(Src::K(0));
        }
        let d = self.fresh(f.ret);
        self.ops.push(Op::Call {
            f: j as u32,
            args: out.into(),
            d: d.clone().into(),
        });
        self.close_scope(held, None);
        let parts: Vec<_> = d.into_iter().map(Src::R).collect();
        Ok(self.value(f.ret, &parts))
    }

    // Loops.
    fn stream(&self, n: &Node) -> bool {
        matches!(n.call(), Ok((op @ ("ints" | "chunks" | "lines" | "words"), _)) if !self.user(op))
    }
    fn add(&mut self, total: Reg, v: Src) {
        self.ops.push(Op::Bin {
            op: Bin::Add,
            ty: U64,
            d: total,
            a: Src::R(total),
            b: v,
        });
    }
    fn state(&mut self, n: &Node) -> R<Src> {
        let state = self.storage(STATE, false, n)?;
        self.host(Host::Zero, &[state, Src::K(STATE)], []);
        Ok(state)
    }
    fn digits(&mut self, buffer: Src, cap: Src, checked: Option<Ty>, n: &Node) -> R<Each> {
        let state = self.state(n)?;
        let (next, stop) = (self.label(), self.label());
        self.mark(next);
        let ty = checked.unwrap_or(U64);
        let [status, v] = self.host(Host::Digits(checked), &[state, buffer, cap], [U64, ty]);
        self.guard(Bin::Ne, U64, status, Src::K(2), "R_DECIMAL", n.span.start);
        self.branch(Bin::Eq, U64, status, Src::K(0), true, stop);
        Ok(Each {
            local: Local::Val(Val::new(ty, v), false),
            next,
            stop,
            range: None,
        })
    }
    fn indexed(&mut self, lo: Src, hi: Src) -> Each {
        let i = self.reg(U64);
        self.set(i, lo);
        let (top, next, stop) = (self.label(), self.label(), self.label());
        self.branch(Bin::Lt, U64, lo, hi, false, stop);
        self.mark(top);
        Each {
            local: Local::Val(Val::new(U64, Src::R(i)), false),
            next,
            stop,
            range: Some((i, hi, top)),
        }
    }
    fn open(&mut self, source: &'a [Node<'a>]) -> R<Each> {
        match source {
            [n] if self.stream(n) => {
                let (op, args) = n.call().ok().unwrap();
                let ty = args
                    .first()
                    .filter(|_| op == "ints")
                    .and_then(|t| Ty::at(t).ok());
                let cap = match &args[usize::from(ty.is_some())..] {
                    [] => match op {
                        "ints" | "chunks" => 65536,
                        _ => LONGEST,
                    },
                    [k] => match self.constant(k) {
                        Some(k) => k,
                        None => return self.no(op, n),
                    },
                    _ => return self.no(op, n),
                };
                let text = matches!(op, "lines" | "words");
                let (limit, cap) = (cap, room(op, cap));
                // The system cannot fill pages that were never touched.
                let p = self.storage(cap, self.frame.is_some(), n)?;
                if op == "ints" {
                    return self.digits(p, Src::K(cap), ty, n);
                }
                if text {
                    let state = self.state(n)?;
                    let (next, stop) = (self.label(), self.label());
                    self.mark(next);
                    let (h, code) = if op == "lines" {
                        (Host::Line, "R_LINE")
                    } else {
                        (Host::Word, "R_WORD")
                    };
                    let [status, base, len] =
                        self.host(h, &[state, p, Src::K(cap), Src::K(limit)], [U64; 3]);
                    self.guard(Bin::Ne, U64, status, Src::K(2), code, n.span.start);
                    self.branch(Bin::Eq, U64, status, Src::K(0), true, stop);
                    return Ok(Each {
                        local: Local::Buf(View {
                            ty: Ty::U(8),
                            base,
                            len,
                        }),
                        next,
                        stop,
                        range: None,
                    });
                }
                let (next, stop) = (self.label(), self.label());
                self.mark(next);
                let [len] = self.host(Host::Read, &[p, Src::K(cap)], [U64]);
                self.branch(Bin::Eq, U64, len, Src::K(0), true, stop);
                Ok(Each {
                    local: Local::Buf(View {
                        ty: Ty::U(8),
                        base: p,
                        len,
                    }),
                    next,
                    stop,
                    range: None,
                })
            }
            [n] => {
                let b = self.buffer(n)?;
                let mut e = self.indexed(Src::K(0), b.len);
                let Local::Val(i, _) = &e.local else {
                    unreachable!()
                };
                let i = i.one;
                e.local = Local::Val(self.take(b.ty, b.base, i), false);
                Ok(e)
            }
            [lo, hi] => {
                let a = self.typed(lo, U64)?;
                let a = self.pin(a, std::slice::from_ref(hi)).one;
                let z = self.typed(hi, U64)?;
                // The body can assign to a variable used as the limit.
                let z = if z.live { self.copy(&z).one } else { z.one };
                Ok(self.indexed(a, z))
            }
            _ => unreachable!(),
        }
    }
    fn close(&mut self, e: Each) {
        if let Some((i, hi, top)) = e.range {
            self.mark(e.next);
            self.add(i, Src::K(1));
            self.branch(Bin::Lt, U64, Src::R(i), hi, true, top);
        } else {
            self.jump(e.next);
        }
        self.mark(e.stop);
    }
    fn scoped(
        &mut self,
        id: &'a Node<'a>,
        e: Each,
        body: &mut dyn FnMut(&mut Self) -> R<()>,
    ) -> R<()> {
        self.scopes.push(HashMap::default());
        self.bind(id, e.local.clone())?;
        self.loops.push(Loop {
            stop: e.stop,
            next: e.next,
            held: self.held.len(),
        });
        body(self)?;
        self.loops.pop();
        self.scopes.pop();
        self.close(e);
        Ok(())
    }
    fn each(
        &mut self,
        id: &'a Node<'a>,
        source: &'a [Node<'a>],
        body: &mut dyn FnMut(&mut Self) -> R<()>,
    ) -> R<()> {
        let saved = self.active;
        let e = self.open(source)?;
        self.scoped(id, e, body)?;
        self.active = saved;
        Ok(())
    }

    // Whole-buffer operations.
    fn total(&mut self, b: View) -> R<Val> {
        if b.ty.bits() == 8 && !matches!(b.ty, Ty::I(_)) {
            let [n] = self.host(Host::Sum8, &[b.base, b.len], [U64]);
            return Ok(Val::new(U64, n));
        }
        let ty = match b.ty {
            Ty::F(_) => Ty::F(64),
            Ty::I(_) => Ty::I(64),
            _ => U64,
        };
        let total = self.reg(ty);
        self.set(total, Src::K(0));
        let e = self.indexed(Src::K(0), b.len);
        let Local::Val(i, _) = &e.local else {
            unreachable!()
        };
        let mut v = self.load(b.ty, b.base, i.one);
        if b.ty == Ty::F(32) {
            v = self.convert(b.ty, ty, v);
        }
        self.ops.push(Op::Bin {
            op: Bin::Add,
            ty,
            d: total,
            a: Src::R(total),
            b: v,
        });
        self.close(e);
        Ok(Val::new(ty, Src::R(total)))
    }
    fn search(&mut self, count: bool, b: View, key: Src) -> R<Val> {
        if b.ty.bits() == 8 {
            let h = if count { Host::Count8 } else { Host::Find8 };
            let [n] = self.host(h, &[b.base, b.len, key], [U64]);
            return Ok(Val::new(U64, n));
        }
        let total = self.reg(U64);
        self.set(total, Src::K(0));
        let e = self.indexed(Src::K(0), b.len);
        let Local::Val(i, _) = &e.local else {
            unreachable!()
        };
        let i = i.one;
        let v = self.load(b.ty, b.base, i);
        if count {
            let hit = self.bin(Bin::Eq, b.ty, v, key);
            self.add(total, hit);
            self.close(e);
        } else {
            self.set(total, i);
            let found = self.label();
            self.branch(Bin::Eq, b.ty, v, key, true, found);
            self.close(e);
            self.set(total, b.len);
            self.mark(found);
        }
        Ok(Val::new(U64, Src::R(total)))
    }
    fn transform(
        &mut self,
        keep: bool,
        id: &'a Node<'a>,
        source: &'a Node<'a>,
        body: &'a Node<'a>,
    ) -> R<Val> {
        let b = self.buffer(source)?;
        let kept = self.reg(U64);
        if keep {
            self.set(kept, Src::K(0));
        }
        let mut e = self.indexed(Src::K(0), b.len);
        let Local::Val(i, _) = &e.local else {
            unreachable!()
        };
        let i = i.one;
        let v = self.take(b.ty, b.base, i);
        e.local = Local::Val(v.clone(), false);
        let next = e.next;
        self.scoped(id, e, &mut |c| {
            if keep {
                c.when(body, false, next)?;
                c.give(b.ty, b.base, Src::R(kept), &v);
                c.add(kept, Src::K(1));
            } else {
                let new = c.typed(body, b.ty)?;
                c.give(b.ty, b.base, i, &new);
            }
            Ok(())
        })?;
        Ok(if keep {
            Val::new(U64, Src::R(kept))
        } else {
            Val::unit()
        })
    }

    /// Evaluate every item before anything is written.
    fn items(&mut self, items: &'a [Node<'a>]) -> R<Vec<Item>> {
        let mut out = Vec::new();
        for (i, x) in items.iter().enumerate() {
            let later = &items[i + 1..];
            out.push(match (&x.form, x.call()) {
                (Form::Text(s), _) => Item::Text(s.as_bytes().to_vec()),
                (_, Ok(("fixed", [v, digits]))) if !self.user("fixed") => {
                    let v = self.expr(v, None)?;
                    let v = self.pin(v, later);
                    let (true, Some(n)) = (v.ty.float(), self.constant(digits)) else {
                        return self.no("fixed", x);
                    };
                    Item::Fixed(self.convert(v.ty, Ty::F(64), v.one), n)
                }
                _ if self.is_view(x) => Item::View(self.buffer(x)?),
                _ => {
                    let v = self.expr(x, None)?;
                    if let Some(Shape::Enum(tags)) = self.records.shape(v.ty) {
                        Item::View(self.spelled(v.one, tags))
                    } else {
                        Item::Value(self.pin(v, later))
                    }
                }
            });
        }
        Ok(out)
    }
    /// The name of a variant, found through a table of ends.
    fn spelled(&mut self, tag: Src, tags: &[String]) -> View {
        let names = self.text(tags.concat().as_bytes()).base;
        let mut ends = vec![0; 4];
        for s in tags {
            let end = u32::from_le_bytes(*ends.last_chunk().unwrap()) + s.len() as u32;
            ends.extend(end.to_le_bytes());
        }
        // Loads from the table need its alignment.
        let pad = self.m.data.len().next_multiple_of(4) - self.m.data.len();
        self.data(&[0; 4][..pad]);
        let ends = self.text(&ends).base;
        let from = self.load(Ty::U(32), ends, tag);
        let next = self.bin(Bin::Add, U64, tag, Src::K(1));
        let to = self.load(Ty::U(32), ends, next);
        View {
            ty: Ty::U(8),
            base: self.bin(Bin::Add, U64, names, from),
            len: self.bin(Bin::Sub, U64, to, from),
        }
    }
    /// A stable merge sort from the bottom up with one place that compares.
    fn arrange(
        &mut self,
        a: &'a Node<'a>,
        names: [&'a Node<'a>; 2],
        less: &'a Node<'a>,
        n: &Node,
    ) -> R<()> {
        let b = self.buffer(a)?;
        let saved = self.active;
        let size = self.records.layout(b.ty).1;
        let spare = if let Src::K(len) = b.len {
            self.storage(len * size, false, n)?
        } else {
            let recursive = self.groups[self.index] != 0;
            let most = if recursive { LOCAL } else { GROWTH };
            let fits = Src::K(most / size);
            self.guard(Bin::Le, U64, b.len, fits, "R_LIST", n.span.start);
            self.grown(&[most], n)?
        };
        let [from, to, width, low, mid, high, i, j, k] = [U64; 9].map(|t| self.reg(t));
        let r = Src::R;
        let (pass, run, step, left, right, done, back) = (
            self.label(),
            self.label(),
            self.label(),
            self.label(),
            self.label(),
            self.label(),
            self.label(),
        );
        for (d, s) in [(from, b.base), (to, spare), (width, Src::K(1))] {
            self.set(d, s);
        }
        self.mark(pass);
        self.branch(Bin::Lt, U64, r(width), b.len, false, done);
        self.set(high, Src::K(0));
        // Merge the next two runs into the other buffer.
        self.mark(run);
        let swap = self.label();
        self.branch(Bin::Lt, U64, r(high), b.len, false, swap);
        for (d, s) in [(low, r(high)), (i, r(high)), (k, r(high))] {
            self.set(d, s);
        }
        for (d, s) in [(mid, low), (high, mid)] {
            let end = self.bin(Bin::Add, U64, r(s), r(width));
            let end = self.bin(Bin::Min, U64, end, b.len);
            self.set(d, end);
        }
        self.set(j, r(mid));
        self.mark(step);
        self.branch(Bin::Lt, U64, r(k), r(high), false, run);
        self.branch(Bin::Lt, U64, r(i), r(mid), false, right);
        self.branch(Bin::Lt, U64, r(j), r(high), false, left);
        let second = self.take(b.ty, r(from), r(j));
        let first = self.take(b.ty, r(from), r(i));
        let pair = names.into_iter().zip([second, first]);
        let mut scope = HashMap::default();
        for (id, v) in pair {
            let Ok(name) = id.name() else {
                return self.no("sort", id);
            };
            scope.insert(name, Local::Val(v, false));
        }
        self.scopes.push(scope);
        // Buffers inside the condition are not fresh.
        self.loops.push(Loop {
            stop: done,
            next: step,
            held: self.held.len(),
        });
        self.when(less, true, right)?;
        self.loops.pop();
        self.scopes.pop();
        for (place, side) in [(left, i), (right, j)] {
            self.mark(place);
            let v = self.take(b.ty, r(from), r(side));
            self.give(b.ty, r(to), r(k), &v);
            self.add(side, Src::K(1));
            self.add(k, Src::K(1));
            self.jump(step);
        }
        self.mark(swap);
        let other = self.reg(U64);
        for (d, s) in [(other, from), (from, to), (to, other)] {
            self.set(d, r(s));
        }
        let wider = self.bin(Bin::Add, U64, r(width), r(width));
        self.set(width, wider);
        self.jump(pass);
        self.mark(done);
        self.branch(Bin::Ne, U64, r(from), b.base, false, back);
        let bytes = self.element(b.ty, Src::K(0), b.len);
        self.host(Host::Copy, &[r(from), bytes, b.base], []);
        self.mark(back);
        self.active = saved;
        Ok(())
    }
    fn print(&mut self, fd: u64, items: &'a [Node<'a>]) -> R<()> {
        let out = self.items(items)?;
        let mut text = Vec::new();
        let count = out.len();
        for (i, item) in out.into_iter().enumerate() {
            if let Item::Text(s) = item {
                text.extend(s);
                continue;
            }
            if !text.is_empty() {
                self.output(fd, &std::mem::take(&mut text));
            }
            let (fd, end) = (Src::K(fd), i + 1 == count);
            let last = Src::K(end.into());
            match item {
                Item::Text(_) => {}
                Item::View(b) => {
                    self.host(Host::PutS, &[fd, b.base, b.len, last], []);
                }
                Item::Fixed(v, digits) => {
                    self.host(Host::PutFixed, &[fd, v, Src::K(digits), last], []);
                }
                Item::Value(v) => {
                    let h = match v.ty {
                        Ty::U(_) => Host::PutU,
                        Ty::I(_) => Host::PutI,
                        Ty::Bool => Host::PutB,
                        Ty::F(_) => Host::PutF(v.ty),
                        _ => return self.no("print", &items[i]),
                    };
                    self.host(h, &[fd, v.one, last], []);
                }
            }
            if end {
                return Ok(());
            }
        }
        text.push(b'\n');
        self.output(fd, &text);
        Ok(())
    }

    fn cond(&mut self, clauses: &'a [Node<'a>], want: Option<Ty>, n: &Node) -> R<Val> {
        let end = self.label();
        let mut result: Option<(Ty, Vec<Reg>)> = None;
        for clause in clauses {
            let Ok([test, body @ ..]) = clause.list() else {
                return self.no("cond", n);
            };
            let next = self.label();
            if !test.is("else") {
                self.when(test, false, next)?;
            }
            if want == Some(Ty::Unit) && matches!(body, [x] if idle(x)) {
                // Nothing to do.
            } else if body.last().is_some_and(|x| self.leaves(x)) {
                self.sequence(body, Some(Ty::Unit))?;
            } else {
                let v = self.sequence(body, result.as_ref().map(|r| r.0).or(want))?;
                if result.is_none() {
                    result = Some((v.ty, self.fresh(v.ty)));
                }
                let (ty, regs) = result.as_ref().unwrap();
                if *ty != v.ty {
                    return self.no("type", n);
                }
                let regs = regs.clone();
                self.assign(&regs, &v);
            }
            self.jump(end);
            self.mark(next);
        }
        self.mark(end);
        let Some((ty, regs)) = result else {
            return Ok(Val::unit());
        };
        let parts: Vec<_> = regs.into_iter().map(Src::R).collect();
        Ok(self.value(ty, &parts))
    }

    fn parse(&mut self, t: &'a Node<'a>, view: &'a Node<'a>, n: &Node) -> R<Val> {
        let Ok(named) = self.records.at(t) else {
            return self.no("parse", n);
        };
        let ty = match self.records.shape(named) {
            Some(Shape::Result(inner)) => *inner,
            _ => named,
        };
        let b = self.buffer(view)?;
        let [code, bits] = self.host(Host::Parse(ty), &[b.base, b.len], [U64, ty]);
        if named == ty {
            self.guard(Bin::Eq, U64, code, Src::K(0), "R_PARSE", n.span.start);
            return Ok(Val::new(ty, bits));
        }
        let good = self.bin(Bin::Eq, U64, code, Src::K(0));
        Ok(self.value(named, &[good, bits, code]))
    }

    /// The type of a field, its first part and its offset in memory.
    fn field(&self, of: Ty, key: &Node) -> R<(Ty, usize, u64)> {
        let Some(Shape::Struct(fields)) = self.records.shape(of) else {
            return self.no("field", key);
        };
        let k = fields.iter().position(|f| key.is(&f.0)).unwrap_or(0);
        let before = fields[..k].iter().map(|f| self.types(f.1).len()).sum();
        Ok((fields[k].1, before, self.records.layout(of).0[before].1))
    }
    fn read_place(&mut self, ty: Ty, place: &Place) -> Val {
        match place {
            Place::Regs(r) => Val {
                ty,
                one: Src::R(r[0]),
                rest: r[1..].iter().copied().map(Src::R).collect(),
                live: true,
            },
            Place::Memory(base, at) => self.fetch(ty, *base, *at),
        }
    }

    /// What an assignment to an element or a field changes.
    fn place(&mut self, n: &'a Node<'a>, later: &[Node]) -> R<(Ty, Place)> {
        if self.handle(n).is_some() {
            let (ty, base) = self.borrow(n, later, None)?;
            return Ok((ty.object().unwrap(), Place::Memory(base, ty.header())));
        }
        match n.call() {
            Ok(("field", [object, key])) => {
                let (of, inner) = self.place(object, later)?;
                if let Some(record) = of.object() {
                    let v = self.read_place(of, &inner);
                    let base = self.pin(v, later).one;
                    if later.iter().any(|n| matches!(n.form, Form::List(_))) {
                        self.retain(base);
                        self.held.push(Held::Object(of, base));
                    }
                    let (ty, _, at) = self.field(record, key)?;
                    return Ok((ty, Place::Memory(base, of.header() + at)));
                }
                let (ty, i, at) = self.field(of, key)?;
                let count = self.types(ty).len();
                Ok(match inner {
                    Place::Regs(r) => (ty, Place::Regs(r[i..i + count].to_vec())),
                    Place::Memory(base, from) => (ty, Place::Memory(base, from + at)),
                })
            }
            Ok(("get", [a, i])) => {
                let b = self.buffer(a)?;
                let k = self.typed(i, U64)?;
                let k = self.pin(k, later).one;
                self.guard(Bin::Lt, U64, k, b.len, "R_BOUNDS", i.span.start);
                Ok((b.ty, Place::Memory(self.element(b.ty, b.base, k), 0)))
            }
            _ => match n.name().ok().and_then(|s| self.lookup(s)) {
                Some(Local::Val(v, _)) => {
                    let regs = v.parts().map(|s| match s {
                        Src::R(r) => r,
                        Src::K(_) => unreachable!(),
                    });
                    Ok((v.ty, Place::Regs(regs.collect())))
                }
                _ => self.no("place", n),
            },
        }
    }

    fn record(&mut self, op: &str, args: &'a [Node<'a>], n: &'a Node<'a>) -> R<Val> {
        let named = |b: &Self, id: &Node| b.records.at(id).ok();
        match (op, args) {
            ("new", [name, values @ ..]) => {
                let Some(t) = named(self, name) else {
                    return self.no(op, n);
                };
                let mut parts = Vec::new();
                let Some(Shape::Struct(fields)) = self.records.shape(t) else {
                    return self.no(op, n);
                };
                let held = self.held.len();
                for (i, (v, (_, ty))) in values.iter().zip(fields).enumerate() {
                    let v = self.typed(v, *ty)?;
                    let v = self.pin(v, &values[i + 1..]);
                    self.keep_alive(&v);
                    parts.extend(v.parts());
                }
                // Until the last field succeeds, early exits own the earlier fields.
                self.held.truncate(held);
                // A later field may assign to a variable read by an earlier one.
                let v = self.value(t, &parts);
                Ok(self.copy(&v))
            }
            ("variant", [name, key]) => {
                let t = named(self, name);
                let Some(Shape::Enum(tags)) = t.and_then(|t| self.records.shape(t)) else {
                    return self.no(op, n);
                };
                let i = tags.iter().position(|s| key.is(s)).unwrap_or(0);
                Ok(Val::new(t.unwrap(), Src::K(i as u64)))
            }
            ("ok" | "err", [name, x]) => {
                let t = named(self, name);
                let Some(Shape::Result(inner)) = t.and_then(|t| self.records.shape(t)) else {
                    return self.no(op, n);
                };
                let good = op == "ok";
                let v = self.typed(x, if good { *inner } else { U64 })?;
                let v = if v.live { self.copy(&v) } else { v };
                let mut parts = vec![Src::K(0); self.types(t.unwrap()).len()];
                parts[0] = Src::K(good.into());
                let last = parts.len() - 1;
                let from = if good { 1 } else { last };
                for (to, s) in parts[from..].iter_mut().zip(v.parts()) {
                    *to = s;
                }
                Ok(self.value(t.unwrap(), &parts))
            }
            ("field", [object, key]) => {
                // A read from a named owner can borrow the whole path. Only
                // the selected value needs to keep any references.
                let mut root = object;
                while let Ok(("field", [parent, _])) = root.call() {
                    root = parent;
                }
                let local = root.atom().ok().and_then(|s| self.lookup(s));
                if matches!(root.call(), Ok(("get", [_, _])))
                    || matches!(local, Some(Local::Val(v, _)) if self.records.managed(v.ty))
                {
                    let (ty, place) = self.place(n, &[])?;
                    let out = self.read_place(ty, &place);
                    self.retain_value(&out);
                    return Ok(out);
                }
                let v = self.expr(object, None)?;
                if let Some(inner) = v.ty.object() {
                    let (ty, _, at) = self.field(inner, key)?;
                    let out = self.fetch(ty, v.one, v.ty.header() + at);
                    self.retain_value(&out);
                    self.release(v.ty, v.one);
                    return Ok(out);
                }
                let (ty, i, _) = self.field(v.ty, key)?;
                let parts: Vec<_> = v.parts().skip(i).take(self.types(ty).len()).collect();
                let mut out = self.value(ty, &parts);
                out.live = v.live;
                // The selected field takes its owners. Drop only the other fields.
                for link in self.records.links(v.ty) {
                    if link.part < i || link.part >= i + parts.len() {
                        self.release(link.ty, v.part(link.part));
                    }
                }
                Ok(out)
            }
            ("is_ok" | "unwrap" | "error", [r]) => {
                let v = self.expr(r, None)?;
                let Some(Shape::Result(inner)) = self.records.shape(v.ty) else {
                    return self.no(op, n);
                };
                let (inner, parts) = (*inner, v.parts().collect::<Vec<_>>());
                let last = parts.len() - 1;
                let (ty, i) = match op {
                    "is_ok" => (Ty::Bool, 0),
                    "unwrap" => (inner, 1),
                    _ => (U64, last),
                };
                if i > 0 {
                    let want = Src::K((op == "unwrap").into());
                    self.guard(Bin::Eq, Ty::Bool, parts[0], want, "R_RESULT", n.span.start);
                }
                let end = if op == "unwrap" { last } else { i + 1 };
                let mut out = self.value(ty, &parts[i..end]);
                out.live = v.live;
                Ok(out)
            }
            _ => self.no(op, n),
        }
    }
}
