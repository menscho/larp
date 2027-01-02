//! Shared allocation and calling convention.
//! Callees normally precede callers so we know which registers a call
//! changes. Calls inside a cycle assume the worst. Allocate disjoint live segments together, with saves around
//! cold calls when that keeps a hot value out of the frame.
use super::build::system::Sys;
use super::*;
use crate::memory::HashMap;

#[path = "vector.rs"]
mod vector;

/// A closed interval of instruction halves: 2k + 2 reads and 2k + 3 writes.
type Span = (u32, u32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Loc {
    /// Never read.
    Gone,
    R(u8),
    X(u8),
    /// A frame slot.
    S(u32),
    /// The shared area for arguments and results beyond the registers.
    A(u32),
    K(u64),
}

pub(super) const MAX_FRAME: u32 = 64 << 10;

/// The bit of a register in a change mask. Float registers follow at 16.
fn bit(l: Loc) -> u32 {
    match l {
        Loc::R(r) => 1 << r,
        Loc::X(x) => 1 << (16 + x),
        _ => 0,
    }
}
pub(super) struct Machine {
    pub ints: &'static [u8],
    pub floats: &'static [u8],
    pub args: [u8; 7],
    pub rets: [u8; 7],
    pub changes: u32,
    pub x64: bool,
}
pub(super) struct Registers {
    pub vector: bool,
    pub(super) machine: &'static Machine,
    pub(super) changes: Vec<u32>,
    pub(super) stack: Vec<u64>,
    // Largest frame and deepest outside call of each recursive group.
    groups: HashMap<u32, (u64, u64)>,
    pub(super) area: u32,
    /// Whether several threads can run functions of the program, and whether
    /// each of them has its own storage.
    pub(super) threaded: bool,
    pub(super) split: bool,
    // The current function.
    pub(super) local: Vec<u32>,
    pub(super) locs: Vec<Loc>,
    pub(super) frame: u32,
    pub(super) keep: Vec<Loc>,
    pub(super) slots: u32,
}
pub(super) struct Generator<'a, A> {
    pub(super) regs: Registers,
    pub(super) m: &'a Module,
    pub(super) a: A,
    /// Start of each function, and what a call to it changes.
    pub(super) starts: Vec<usize>,
    pub(super) calls: Vec<(usize, u32)>,
    /// Jumps to the trap with this number.
    pub(super) traps: Vec<(u64, u64)>,
    pub(super) consts: Vec<u8>,
    pub(super) seen: HashMap<u64, u32>,
    pub(super) symbols: Vec<&'a str>,
    pub(super) popcnt: bool,
}

// Symbols of the generated object, before the services by name.
pub(super) const DATA: u32 = 0;
pub(super) const STORAGE: u32 = 1;
pub(super) const CONSTS: u32 = 2;
pub(super) const TEXTS: u32 = 3;
pub(super) const AREA: u32 = 4;
pub(super) const CODE: u32 = 5;
pub(super) const FIXED: u32 = 6;

/// The function that another thread runs for this service.
pub(super) fn callback(op: &Op) -> Option<usize> {
    match op {
        Op::Host {
            h: Host::Parts(f), ..
        } => Some(*f as usize),
        Op::Host {
            h: Host::Sys(Sys::Launch),
            args,
            ..
        } => match args[0] {
            Src::K(f) => Some(f as usize),
            Src::R(_) => None,
        },
        _ => None,
    }
}

fn reads(op: &Op, mut f: impl FnMut(Reg)) {
    let mut one = |s: &Src| {
        if let Src::R(r) = s {
            f(*r);
        }
    };
    match op {
        Op::Set { s, .. } => one(s),
        Op::Un { a, .. } | Op::Cast { a, .. } => one(a),
        Op::Bin { a, b, .. } | Op::Guard { a, b, .. } | Op::Branch { a, b, .. } => {
            one(a);
            one(b);
        }
        Op::Load { base, i, .. } => {
            one(base);
            one(i);
        }
        Op::Store { base, i, v, .. } => {
            one(base);
            one(i);
            one(v);
        }
        Op::Call { args, .. } | Op::Host { args, .. } => args.iter().for_each(one),
        Op::Ret { v } => v.iter().for_each(one),
        Op::Exit { v } => one(v),
        Op::Jump { .. } | Op::Addr { .. } | Op::Trap { .. } => {}
    }
}
/// Operations that matter only through their single result.
fn pure(op: &Op) -> Option<Reg> {
    match op {
        Op::Set { d, .. }
        | Op::Un { d, .. }
        | Op::Cast { d, .. }
        | Op::Bin { d, .. }
        | Op::Load { d, .. }
        | Op::Addr { d, .. } => Some(*d),
        _ => None,
    }
}
pub fn target(op: &Op) -> Option<usize> {
    match op {
        Op::Jump { to } | Op::Branch { to, .. } => Some(*to as usize),
        _ => None,
    }
}
fn stops(op: &Op) -> bool {
    matches!(
        op,
        Op::Jump { .. } | Op::Ret { .. } | Op::Trap { .. } | Op::Exit { .. }
    )
}

/// Write a result directly into the variable that receives it next.
pub(super) fn join(ops: &mut [Op], names: usize, local: impl Fn(Reg) -> usize) -> Vec<u8> {
    let mut uses = vec![0u8; names];
    let mut marked = vec![false; ops.len() + 1];
    for op in ops.iter() {
        if let Some(t) = target(op) {
            marked[t] = true;
        }
    }
    // A loop's final test often still names the temporary copied to
    // the induction variable. Use its new name up to the next label.
    for k in 1..ops.len() {
        let Op::Set { d, s: Src::R(src) } = ops[k] else {
            continue;
        };
        if d == src {
            continue;
        }
        let rename = |x: &mut Src| {
            if *x == Src::R(src) {
                *x = Src::R(d)
            }
        };
        for j in k + 1..ops.len().min(k + 7) {
            if marked[j] {
                break;
            }
            let op = &mut ops[j];
            match op {
                Op::Branch { a, b, .. } | Op::Guard { a, b, .. } | Op::Bin { a, b, .. } => {
                    rename(a);
                    rename(b);
                }
                Op::Load { i, .. } => rename(i),
                Op::Set { .. } => {}
                _ => break,
            }
            if pure(op).is_some_and(|r| r == src || r == d) {
                break;
            }
        }
    }
    for op in ops.iter() {
        reads(op, |r| uses[local(r)] = uses[local(r)].saturating_add(1));
        writes(op, |r| uses[local(r)] = uses[local(r)].saturating_add(16));
    }
    for k in 1..ops.len() {
        let Op::Set { d, s: Src::R(s) } = ops[k] else {
            continue;
        };
        if marked[k] || uses[local(s)] != 17 || pure(&ops[k - 1]) != Some(s) {
            continue;
        }
        match &mut ops[k - 1] {
            Op::Set { d: t, .. }
            | Op::Un { d: t, .. }
            | Op::Cast { d: t, .. }
            | Op::Bin { d: t, .. }
            | Op::Load { d: t, .. }
            | Op::Addr { d: t, .. } => *t = d,
            _ => unreachable!(),
        }
        ops[k] = Op::Set { d, s: Src::R(d) };
    }
    uses
}
pub(super) fn displacement(add: &Op, access: &mut Op, single: impl Fn(Reg) -> bool) -> Option<i32> {
    let Op::Bin {
        op: op @ (Bin::Add | Bin::Sub),
        ty: Ty::U(64) | Ty::I(64),
        d,
        a: Src::R(x),
        b: Src::K(k),
    } = *add
    else {
        return None;
    };
    let (Op::Load { ty, i, .. } | Op::Store { ty, i, .. }) = access else {
        return None;
    };
    if *i != Src::R(d) || !single(d) {
        return None;
    }
    let delta = if op == Bin::Add {
        k
    } else {
        0u64.wrapping_sub(k)
    };
    let offset = i32::try_from(delta.wrapping_mul(size(*ty)) as i64).ok()?;
    *i = Src::R(x);
    Some(offset)
}

pub(super) fn rotation(ops: &[Op], single: impl Fn(Reg) -> bool) -> Option<Op> {
    let (left, right, combine, sub) = match ops {
        [l, r, c] => (l, r, c, None),
        [l, sub, r, c] | [l, sub, Op::Guard { .. }, r, c] => (l, r, c, Some(sub)),
        _ => return None,
    };
    let Op::Bin {
        op: Bin::Shl,
        ty: ty @ Ty::U(bits @ (32 | 64)),
        d: x,
        a,
        b,
    } = *left
    else {
        return None;
    };
    let Op::Bin {
        op: Bin::Shr,
        ty: t,
        d: y,
        a: v,
        b: n,
    } = *right
    else {
        return None;
    };
    let Op::Bin {
        op: Bin::Or,
        ty: u,
        d,
        a: Src::R(p),
        b: Src::R(q),
    } = *combine
    else {
        return None;
    };
    if ty != t || ty != u || a != v || (x, y) != (p, q) || !single(x) || !single(y) {
        return None;
    }
    let width = u64::from(bits);
    match (sub, b, n) {
        (None, Src::K(i), Src::K(j)) if i < width && j == width - i => {}
        (
            Some(Op::Bin {
                op: Bin::Sub,
                ty: st,
                d: r,
                a: Src::K(w),
                b: s,
            }),
            _,
            Src::R(z),
        ) if st.integer() && *w == width && *r == z && *s == b && a != n && b != n => {}
        _ => return None,
    }
    Some(Op::Bin {
        op: Bin::Shl,
        ty,
        d,
        a,
        b,
    })
}

impl Host {
    /// The runtime function and the constants that follow its arguments. A
    /// worker passes a place for the second result as the last argument.
    pub(super) fn abi(self, worker: bool) -> (&'static str, Vec<u64>) {
        let kind = |ty: Ty| match ty {
            Ty::I(_) => 1,
            Ty::F(_) => 2,
            _ => 0,
        };
        let mut extra = Vec::new();
        let name = match self {
            Host::Write => "host_write",
            Host::PutU => "host_put_u",
            Host::PutI => "host_put_i",
            Host::PutB => "host_put_b",
            Host::PutF(Ty::F(32)) => "host_put_f32",
            Host::PutF(_) => "host_put_f64",
            Host::PutS => "host_put_s",
            Host::PutFixed => "host_put_fixed",
            Host::Read => "host_read",
            Host::Digits(None) => "host_digits",
            Host::Digits(Some(ty)) => {
                extra.push(ty.bits().into());
                if kind(ty) == 1 {
                    "host_digits_i"
                } else {
                    "host_digits_u"
                }
            }
            Host::Line => "host_line",
            Host::Word => "host_word",
            Host::Parse(ty) if worker => {
                extra.extend([ty.bits().into(), kind(ty)]);
                "host_worker_parse"
            }
            Host::Cut if worker => "host_worker_cut",
            Host::Key | Host::KeyAny if worker => "host_worker_key",
            Host::Parse(ty) => {
                extra.push(ty.bits().into());
                ["host_parse_u", "host_parse_i", "host_parse_f"][kind(ty) as usize]
            }
            Host::Sort(Ty::U(16)) => "host_sort_u16",
            Host::Sort(Ty::U(32)) => "host_sort_u32",
            Host::Sort(Ty::U(64)) => "host_sort_u64",
            Host::Sort(ty) => {
                extra.extend([u64::from(ty.bits()), kind(ty)]);
                "host_sort"
            }
            Host::ArgCount => "host_arg_count",
            Host::Arg => "host_arg",
            Host::Count8 => "host_count8",
            Host::Find8 => "host_find8",
            Host::Sum8 => "host_sum8",
            Host::Zero => "host_zero",
            Host::Release => "host_release",
            Host::Copy => "host_copy",
            Host::Equal => "host_equal",
            Host::Less => "host_less",
            Host::Dict => "host_dict",
            Host::Slot => "host_slot",
            Host::Key => "host_key",
            Host::Table => "host_table",
            Host::SlotAny => "host_slot_any",
            Host::KeyAny => "host_key_any",
            Host::Show(Ty::F(32)) => "host_show_f32",
            Host::Show(Ty::Bool) => "host_show_b",
            Host::Show(ty) => ["host_show_u", "host_show_i", "host_show_f64"][kind(ty) as usize],
            Host::ShowFixed => "host_show_fixed",
            Host::Cut => "host_cut",
            Host::Utf8 => "host_utf8",
            Host::Hex => "host_hex",
            Host::Flush => "host_flush",
            Host::Vector(name) => name,
            Host::Sys(s) => s.symbol(),
            Host::Parts(_) => "host_parts",
            Host::Native(_) => unreachable!("only for Windows"),
        };
        (name, extra)
    }
}

pub(super) struct Plan {
    pub ops: Vec<Op>,
    pub dead: Vec<bool>,
    pub loops: Vec<bool>,
    pub heads: Vec<bool>,
    /// Branches whose destination does not read the register they test.
    pub drops: Vec<bool>,
    pub uses: Vec<u8>,
    pub incoming: Vec<u8>,
    pub rotate: Vec<bool>,
    pub offsets: Vec<i32>,
    pub moves: Vec<(usize, usize, Loc, bool)>,
    pub params: Vec<(Loc, Loc)>,
    pub rets: Vec<Loc>,
    pub saves: Vec<u32>,
    pub base: u32,
}
impl<'a, A: Default> Generator<'a, A> {
    pub fn new(m: &'a Module, popcnt: bool, machine: &'static Machine) -> Self {
        Self {
            m,
            a: A::default(),
            starts: vec![usize::MAX; m.funcs.len()],
            calls: Vec::new(),
            traps: Vec::new(),
            consts: Vec::new(),
            seen: HashMap::default(),
            symbols: Vec::new(),
            popcnt,
            regs: Registers {
                machine,
                vector: machine.x64,
                changes: vec![machine.changes; m.funcs.len()],
                stack: vec![0; m.funcs.len()],
                groups: HashMap::default(),
                area: 0,
                threaded: m
                    .funcs
                    .iter()
                    .flat_map(|f| &f.ops)
                    .any(|op| callback(op).is_some()),
                split: m.threads(),
                local: vec![u32::MAX; m.regs.len()],
                locs: Vec::new(),
                frame: 0,
                keep: Vec::new(),
                slots: 0,
            },
        }
    }
}
impl<'a, A> Generator<'a, A> {
    pub fn symbol(&mut self, name: &'a str) -> u32 {
        let at = self
            .symbols
            .iter()
            .position(|s| *s == name)
            .unwrap_or_else(|| {
                self.symbols.push(name);
                self.symbols.len() - 1
            });
        FIXED + at as u32
    }
    #[inline(never)]
    pub fn at(&self, r: Reg) -> Loc {
        self.regs.at(r)
    }
    #[inline(never)]
    pub fn src(&self, s: Src) -> Loc {
        match s {
            Src::R(r) => self.at(r),
            Src::K(k) => Loc::K(k),
        }
    }
}
impl Registers {
    fn at(&self, r: Reg) -> Loc {
        self.locs[self.local[r as usize] as usize]
    }
    /// Fixed places for a list of values, by type.
    #[inline(never)]
    pub fn places(&mut self, types: impl Iterator<Item = bool>, ints: &[u8; 7]) -> Vec<Loc> {
        let (mut i, mut x, mut a) = (0usize, 0, 0);
        let places = types
            .map(|float| {
                if float && x < 6 {
                    x += 1;
                    Loc::X(x - 1)
                } else if !float && i < 7 {
                    i += 1;
                    Loc::R(ints[i - 1])
                } else {
                    a += 1;
                    Loc::A(a - 1)
                }
            })
            .collect();
        if !self.threaded {
            self.area = self.area.max(a);
        }
        places
    }

    /// Stack below a call, once everything that it reaches is compiled.
    pub fn depth(&self, m: &Module, f: usize) -> u64 {
        let group = self.groups.get(&m.funcs[f].group);
        group.map_or(self.stack[f], |g| NEST * g.0 + g.1)
    }

    pub fn plan(&mut self, m: &Module, index: usize) -> Option<Plan> {
        let machine = self.machine;
        let saved = |l| bit(l) & machine.changes == 0;

        let f = &m.funcs[index];
        // Number this function's registers from zero.
        let mut names = Vec::new();
        for r in &f.params {
            self.local[*r as usize] = names.len() as u32;
            names.push(*r);
        }
        let mut ops = f.ops.clone();
        for op in &ops {
            let mut name = |r: Reg| {
                if self.local[r as usize] == u32::MAX {
                    self.local[r as usize] = names.len() as u32;
                    names.push(r);
                }
            };
            reads(op, &mut name);
            writes(op, &mut name);
        }
        let local = |r: Reg| self.local[r as usize] as usize;
        if self.vector {
            vector::rewrite(&mut ops, names.len(), local, self.threaded);
        }
        let uses = join(&mut ops, names.len(), local);
        let float: Vec<bool> = names.iter().map(|r| m.regs[*r as usize].float()).collect();

        // Blocks, and how deeply loops nest around each instruction.
        let n = ops.len();
        let mut rotate = vec![false; n];
        let mut heads = vec![false; n + 1];
        let mut nest = vec![0i32; n + 1];
        let mut loops = vec![false; n + 1];
        heads[0] = true;
        heads[n] = true;
        let mut incoming = vec![0u8; n + 1];
        for (k, op) in ops.iter().enumerate() {
            if let Some(t) = target(op) {
                heads[t] = true;
                incoming[t] = incoming[t].saturating_add(1);
                heads[k + 1] = true;
                if t <= k {
                    nest[t] += 1;
                    nest[k + 1] -= 1;
                    loops[t] = true;
                }
            } else if stops(op) {
                heads[k + 1] = true;
            }
        }
        // Keep both shift guards. Only the shifts and their join
        // change, before liveness discards their unused temporaries.
        if machine.x64 {
            for k in 2..n {
                if !matches!(ops[k], Op::Bin { op: Bin::Or, .. }) {
                    continue;
                }
                for start in (k.saturating_sub(4)..=k - 2).rev() {
                    if let Some(op) = rotation(&ops[start..=k], |r| uses[local(r)] == 17)
                        && !heads[start + 1..=k].contains(&true)
                    {
                        ops[k] = op;
                        rotate[k] = true;
                        break;
                    }
                }
            }
        }
        let mut offsets = vec![0; n];
        if machine.x64 {
            for k in 1..n {
                if !heads[k] && matches!(ops[k], Op::Load { .. } | Op::Store { .. }) {
                    let (prior, rest) = ops.split_at_mut(k);
                    offsets[k] =
                        displacement(&prior[k - 1], &mut rest[0], |r| uses[local(r)] == 17)
                            .unwrap_or(0);
                }
            }
        }
        for k in 1..=n {
            nest[k] += nest[k - 1];
        }
        let starts: Vec<usize> = (0..n).filter(|k| heads[*k]).collect();
        let mut block = vec![0; n + 1];
        for (b, w) in starts.iter().enumerate() {
            block[*w] = b;
        }
        let end = |b: usize| starts.get(b + 1).copied().unwrap_or(n);

        // Live registers at the start of each block, to a fixed point. Code
        // whose result nobody reads does not keep its operands alive.
        let words = names.len().div_ceil(64).max(1);
        let mut live = vec![0u64; words * starts.len()];
        let mut now = vec![0u64; words];
        let set = |v: &mut [u64], i: usize| v[i / 64] |= 1 << (i % 64);
        let clear = |v: &mut [u64], i: usize| v[i / 64] &= !(1 << (i % 64));
        let has = |v: &[u64], i: usize| v[i / 64] >> (i % 64) & 1 != 0;
        let after = |live: &[u64], now: &mut [u64], b: usize| {
            now.fill(0);
            let last = end(b) - 1;
            let mut join = |b: usize| {
                for (x, y) in now.iter_mut().zip(&live[b * words..][..words]) {
                    *x |= y;
                }
            };
            if let Some(t) = target(&ops[last]) {
                join(block[t]);
            }
            if !stops(&ops[last]) && last + 1 < n {
                join(b + 1);
            }
        };
        loop {
            let mut same = true;
            for b in (0..starts.len()).rev() {
                after(&live, &mut now, b);
                for op in ops[starts[b]..end(b)].iter().rev() {
                    if pure(op).is_some_and(|d| !has(&now, local(d))) {
                        continue;
                    }
                    writes(op, |r| clear(&mut now, local(r)));
                    reads(op, |r| set(&mut now, local(r)));
                }
                let old = &mut live[b * words..][..words];
                if *old != *now {
                    old.copy_from_slice(&now);
                    same = false;
                }
            }
            if same {
                break;
            }
        }

        // Walk backwards to keep holes between definitions and across
        // disjoint paths. Each segment ends at a read or a block boundary.
        let mut spans = vec![Vec::<Span>::new(); names.len()];
        let mut until = vec![0u32; names.len()];
        let mut heat = vec![0f32; names.len()];
        let mut dead = vec![false; n];
        let weight = |k: usize| (1u32 << (3 * nest[k].min(8))) as f32;
        let each = |now: &[u64], f: &mut dyn FnMut(usize)| {
            for (w, &word) in now.iter().enumerate() {
                let mut word = word;
                while word != 0 {
                    f(64 * w + word.trailing_zeros() as usize);
                    word &= word - 1;
                }
            }
        };
        for (b, &start) in starts.iter().enumerate().rev() {
            after(&live, &mut now, b);
            each(&now, &mut |i| until[i] = 2 * end(b) as u32 + 1);
            for k in (start..end(b)).rev() {
                let op = &ops[k];
                if pure(op).is_some_and(|d| !has(&now, local(d))) {
                    dead[k] = true;
                    continue;
                }
                let heavy = weight(k);
                let at = 2 * k as u32 + 2;
                writes(op, |r| {
                    let i = local(r);
                    // Reserve even a dead service result: the call writes it.
                    spans[i].push((at + 1, until[i].max(at + 1)));
                    if has(&now, i) {
                        heat[i] += heavy;
                    }
                    until[i] = 0;
                    clear(&mut now, i);
                });
                reads(op, |r| {
                    let i = local(r);
                    until[i] = until[i].max(at);
                    heat[i] += heavy;
                    set(&mut now, i);
                });
            }
            each(&now, &mut |i| {
                spans[i].push((2 * start as u32 + 2, until[i]));
                until[i] = 0;
            });
        }
        // What calls change, by position.
        let mut calls: Vec<(u32, u32)> = Vec::new();
        for (k, op) in ops.iter().enumerate() {
            match op {
                Op::Call { f, .. } => calls.push((2 * k as u32 + 2, self.changes[*f as usize])),
                Op::Host { .. } => calls.push((2 * k as u32 + 2, machine.changes)),
                _ => {}
            }
        }
        let params: Vec<bool> = f.params.iter().map(|r| float[local(*r)]).collect();
        let places = self.places(params.iter().copied(), &machine.args);
        let local = |r: Reg| self.local[r as usize] as usize;

        // A register that a value would like to share, to save a move.
        let mut wish: Vec<Option<Loc>> = vec![None; names.len()];
        let mut friend: Vec<Vec<usize>> = vec![Vec::new(); names.len()];
        for (r, p) in f.params.iter().zip(&places) {
            wish[local(*r)] = Some(*p);
        }
        for (k, op) in ops.iter().enumerate() {
            if dead[k] {
                continue;
            }
            let pair = match op {
                Op::Set { d, s: Src::R(s) } => Some((*d, *s)),
                Op::Bin {
                    d,
                    a: Src::R(s),
                    op,
                    ..
                } if !op.compares() => Some((*d, *s)),
                Op::Cast {
                    d, a: Src::R(s), ..
                } => Some((*d, *s)),
                _ => None,
            };
            if let Some((x, y)) = pair
                && x != y
                && float[local(x)] == float[local(y)]
            {
                friend[local(x)].push(local(y));
                friend[local(y)].push(local(x));
            }
            if let Op::Host { args, .. } = op {
                for (s, r) in args.iter().zip(machine.args).skip(2).take(2) {
                    if let Src::R(x) = s {
                        wish[local(*x)].get_or_insert(Loc::R(r));
                    }
                }
            }
            let Op::Call { args, f, .. } = op else {
                continue;
            };
            let types: Vec<bool> = m.funcs[*f as usize]
                .params
                .iter()
                .map(|r| m.regs[*r as usize].float())
                .collect();
            let (mut i, mut x) = (0, 0);
            for (s, float) in args.iter().zip(types) {
                let k = if float { &mut x } else { &mut i };
                *k += 1;
                if let Src::R(r) = s {
                    let place = if float {
                        Loc::X(*k as u8 - 1)
                    } else {
                        Loc::R(*machine.args.get(*k - 1).unwrap_or(&0))
                    };
                    wish[local(*r)].get_or_insert(place);
                }
            }
        }

        // Hot values with short lives choose first.
        let mut order = Vec::new();
        for i in 0..names.len() {
            if heat[i] > 0.0 {
                // The bits of positive floats order like the numbers.
                let worth =
                    heat[i] / (spans[i].iter().map(|(a, b)| b - a + 1).sum::<u32>() + 7) as f32;
                order.push((u64::from(!worth.to_bits()), i as u64));
            }
        }
        arrange(&mut order);
        let mut taken = vec![std::collections::BTreeMap::<u32, u32>::new(); 32];
        let mut saves = vec![0u32; calls.len()];
        let mut spill = 0u32;
        let mut locs = vec![Loc::Gone; names.len()];
        let mut slots = Vec::<std::collections::BTreeMap<u32, u32>>::new();
        // Windows passes the fifth argument directly above the shadow space.
        let outgoing = ops
            .iter()
            .filter_map(|op| match op {
                Op::Host {
                    h: Host::Sys(_) | Host::Native(_),
                    args,
                    ..
                } => Some(args.len().saturating_sub(4)),
                Op::Host {
                    h: Host::Parse(_) | Host::Cut | Host::Key | Host::KeyAny,
                    ..
                } if self.threaded => Some(2),
                Op::Call { args, d, .. } if self.threaded => {
                    Some(args.len().max(d.len()).saturating_sub(6))
                }
                _ => None,
            })
            .max()
            .unwrap_or(0);
        let mut used = 0u32;
        for (_, i) in order {
            let i = i as usize;
            let ranges = &spans[i];
            let index = |l: Loc| bit(l).trailing_zeros() as usize;
            let fits = |l: &Loc| {
                ranges.iter().all(|&(a, b)| {
                    taken[index(*l)]
                        .range(..=b)
                        .next_back()
                        .is_none_or(|(_, end)| *end < a)
                })
            };
            let crossed = || {
                ranges.iter().flat_map(|&(a, b)| {
                    let from = calls.partition_point(|c| c.0 < a);
                    calls
                        .iter()
                        .enumerate()
                        .skip(from)
                        .take_while(move |(_, c)| c.0 < b)
                })
            };
            let lost = crossed().fold(0, |m, (_, c)| m | c.1);
            let free = |l: &Loc| bit(*l) & lost == 0 && fits(l);
            let pool = |l: &Loc| match l {
                Loc::R(r) => !float[i] && machine.ints.contains(r),
                Loc::X(x) => float[i] && machine.floats.contains(x),
                _ => false,
            };
            let near = friend[i]
                .iter()
                .map(|f| locs[*f])
                .chain(wish[i])
                .filter(pool)
                .find(free);
            let best = near.or_else(|| {
                // Prefer registers that need no saving, or are saved already.
                let all: Vec<Loc> = if float[i] {
                    machine.floats.iter().map(|x| Loc::X(*x)).collect()
                } else {
                    machine.ints.iter().map(|r| Loc::R(*r)).collect()
                };
                let cheap = |l: &Loc| !saved(*l) || used & bit(*l) != 0;
                all.iter()
                    .copied()
                    .filter(cheap)
                    .find(free)
                    .or_else(|| {
                        // Saving costs two memory accesses.
                        all.iter().copied().filter(|_| heat[i] > 2.0).find(free)
                    })
                    .or_else(|| {
                        // Split at clobbering calls only if the save and restore
                        // cost less than the loads and stores they replace.
                        let l = all.into_iter().filter(fits).find(|l| lost & bit(*l) != 0)?;
                        let affected = || crossed().filter(|(_, c)| c.1 & bit(l) != 0);
                        let cost = affected()
                            .map(|(_, c)| 2.0 * weight(c.0 as usize / 2 - 1))
                            .sum::<f32>();
                        if cost >= heat[i] {
                            return None;
                        }
                        for (j, _) in affected() {
                            saves[j] |= bit(l);
                            spill = spill.max(saves[j].count_ones());
                        }
                        Some(l)
                    })
            });
            locs[i] = best.unwrap_or_else(|| {
                let k = slots
                    .iter()
                    .position(|slot| {
                        ranges.iter().all(|&(a, b)| {
                            slot.range(..=b).next_back().is_none_or(|(_, end)| *end < a)
                        })
                    })
                    .unwrap_or_else(|| {
                        slots.push(Default::default());
                        slots.len() - 1
                    });
                slots[k].extend(ranges.iter().copied());
                Loc::S((outgoing + k) as u32)
            });
            if let Some(l) = best {
                taken[index(l)].extend(ranges.iter().copied());
                used |= bit(l);
            }
        }

        // A straight-line loop has a single fall-through entry and exit.
        // Borrow idle registers across the back edge, copying only on the
        // outside. A jump from elsewhere must never bypass the reload.
        let mut moves = Vec::new();
        if !slots.is_empty() {
            let mut count = vec![0u32; names.len()];
            let mut hot = Vec::new();
            for (b, &start) in starts.iter().enumerate() {
                let stop = end(b);
                if incoming[start] != 1
                    || !matches!(ops[stop-1],Op::Branch{to,..} if to as usize==start)
                    || start > 0 && loops[start - 1] && matches!(ops[start - 1], Op::Branch { .. })
                    || ops[start..stop]
                        .iter()
                        .any(|op| matches!(op, Op::Call { .. } | Op::Host { .. }))
                {
                    continue;
                }
                let mut touch = |r: Reg| {
                    let i = local(r);
                    if matches!(locs[i], Loc::S(_)) {
                        if count[i] == 0 {
                            hot.push(i);
                        }
                        count[i] += 1;
                    }
                };
                for k in start..stop {
                    if !dead[k] {
                        reads(&ops[k], &mut touch);
                        writes(&ops[k], &mut touch);
                    }
                }
                hot.sort_unstable_by_key(|i| !count[*i]);
                let mut busy = 0;
                for i in hot.drain(..) {
                    let hits = std::mem::take(&mut count[i]);
                    let free = |l: &Loc| {
                        let j = bit(*l).trailing_zeros() as usize;
                        busy & bit(*l) == 0
                            && taken[j]
                                .range(..=2 * stop as u32 + 1)
                                .next_back()
                                .is_none_or(|(_, last)| *last < 2 * start as u32 + 2)
                    };
                    let place = if float[i] {
                        machine.floats.iter().copied().map(Loc::X).find(free)
                    } else {
                        machine.ints.iter().copied().map(Loc::R).find(free)
                    };
                    if let Some(l) = place
                        && (hits > 1 || used & bit(l) != 0 || !saved(l))
                    {
                        busy |= bit(l);
                        used |= bit(l);
                        let enter = has(&live[b * words..], i);
                        let leave = b + 1 < starts.len() && has(&live[(b + 1) * words..], i);
                        moves.push((start, i, l, enter));
                        moves.push((stop, i, locs[i], leave));
                    }
                }
            }
            moves.sort_by_key(|m| m.0);
        }

        self.keep = (0..16)
            .map(Loc::R)
            .chain((0..16).map(Loc::X))
            .filter(|l| saved(*l) && used & bit(*l) != 0)
            .collect();
        // Only startup calls the entry, and it never returns to its caller.
        if index == m.entry as usize {
            self.keep.clear();
        }
        let base = (outgoing + slots.len()) as u32;
        self.slots = (base + spill).next_multiple_of(2);
        let calling = ops
            .iter()
            .any(|o| matches!(o, Op::Call { .. } | Op::Host { .. } | Op::Exit { .. }));
        let bytes = 8 * self.slots + 16 * self.keep.len() as u32;
        // Calls need shadow space, and a stack aligned to 16 bytes.
        self.frame = if !machine.x64 {
            (8 * self.slots + 8 * self.keep.len() as u32 + 8).next_multiple_of(16)
        } else if bytes == 0 && !calling {
            0
        } else {
            32 + bytes + 8
        };
        if self.frame > MAX_FRAME {
            return None;
        }
        let returned: Vec<bool> = f.returns.iter().map(|t| t.float()).collect();
        let rets = self.places(returned.into_iter(), &machine.rets);
        let volatile = |m: u32| m & machine.changes;
        let mut changes = volatile(used);
        let mut below = 0;
        for l in places.iter().chain(&rets) {
            changes |= volatile(bit(*l));
        }
        for (_, m) in &calls {
            changes |= m;
        }
        for op in &ops {
            if let Op::Call { f: to, .. } = op
                && (f.group == 0 || m.funcs[*to as usize].group != f.group)
            {
                below = below.max(self.depth(m, *to as usize));
            }
        }
        self.changes[index] = changes;
        let frame = u64::from(self.frame) + 8;
        if f.group == 0 {
            self.stack[index] = below + frame;
        } else {
            let g = self.groups.entry(f.group).or_default();
            *g = (g.0.max(frame), g.1.max(below));
        }
        self.locs = locs;

        // A parameter that only unreachable code reads has no claim to its
        // place at the entry. Its copy could hit one that is needed.
        let params: Vec<_> = f
            .params
            .iter()
            .zip(&places)
            .enumerate()
            .filter(|(i, _)| has(&live, *i))
            .map(|(_, (r, p))| (self.at(*r), *p))
            .collect();
        let drops = ops
            .iter()
            .map(|op| match *op {
                Op::Branch {
                    a: Src::R(r), to, ..
                } => {
                    let live = &live[block[to as usize] * words..];
                    !has(live, self.local[r as usize] as usize)
                }
                _ => false,
            })
            .collect();

        Some(Plan {
            ops,
            dead,
            loops,
            heads,
            drops,
            uses,
            incoming,
            rotate,
            offsets,
            moves,
            params,
            rets,
            saves,
            base,
        })
    }
}
pub(super) trait Copies {
    fn transfer(&mut self, d: Loc, s: Loc);
    fn swap(&mut self, d: Loc, s: Loc);
    /// Copy several values at once, as if all sources were read first.
    fn copy(&mut self, moves: &[(Loc, Loc)]) {
        let mut regs: Vec<(Loc, Loc)> = Vec::new();
        let (mut late, mut wide) = (Vec::new(), Vec::new());
        for &(d, s) in moves {
            match (d, s) {
                (Loc::Gone, _) | (_, Loc::Gone) => {}
                _ if d == s => {}
                (Loc::S(_) | Loc::A(_), Loc::R(_) | Loc::X(_)) => self.transfer(d, s),
                (Loc::S(_) | Loc::A(_), _) => wide.push((d, s)),
                (Loc::R(_), Loc::R(_)) | (Loc::X(_), Loc::X(_)) => regs.push((d, s)),
                _ => late.push((d, s)),
            }
        }
        // Memory to memory needs rax, which is free on one side of a call.
        let busy = moves.iter().any(|m| m.1 == Loc::R(0));
        let through = |g: &mut Self| {
            for &(d, s) in &wide {
                g.transfer(d, s);
            }
        };
        if !busy {
            through(self);
        }
        while !regs.is_empty() {
            if let Some(i) = regs.iter().position(|m| !regs.iter().any(|n| n.1 == m.0)) {
                let (d, s) = regs.swap_remove(i);
                self.transfer(d, s);
                continue;
            }
            // Only cycles remain. A swap settles one member of a cycle.
            let (d, s) = regs.swap_remove(0);
            self.swap(d, s);
            for m in &mut regs {
                if m.1 == d {
                    m.1 = s;
                }
            }
            regs.retain(|m| m.0 != m.1);
        }
        if busy {
            through(self);
        }
        for (d, s) in late {
            self.transfer(d, s);
        }
    }
}
pub(super) fn order(m: &Module) -> Vec<usize> {
    // Callees before callers.
    let mut order = Vec::new();
    let mut state = vec![0u8; m.funcs.len()];
    let mut pending = vec![m.entry as usize];
    while let Some(&i) = pending.last() {
        if state[i] == 0 {
            state[i] = 1;
            for op in &m.funcs[i].ops {
                if let Some(f) = callback(op)
                    && state[f] == 0
                {
                    pending.push(f);
                }
                if let Op::Call { f, .. } = op
                    && state[*f as usize] == 0
                {
                    pending.push(*f as usize);
                }
            }
        } else {
            pending.pop();
            if state[i] == 1 {
                state[i] = 2;
                order.push(i);
            }
        }
    }
    order
}
pub(super) fn traps(
    m: &Module,
    mut traps: Vec<(u64, u64)>,
    mut emit: impl FnMut(Option<i32>, usize),
) -> Option<Vec<u8>> {
    let mut texts = Vec::new();
    arrange(&mut traps);
    let mut last = None;
    for (id, at) in traps {
        let first = if last != Some(id) {
            last = Some(id);
            let text = &m.traps[id as usize];
            texts.push(u8::try_from(text.len() + 1).ok()?);
            let offset = texts.len() as i32;
            texts.extend_from_slice(text.as_bytes());
            texts.push(b'\n');
            Some(offset)
        } else {
            None
        };
        emit(first, at as usize);
    }
    Some(texts)
}

pub(super) fn object<'a>(
    m: &'a Module,
    code: Vec<u8>,
    relocs: Vec<crate::link::Reloc>,
    consts: Vec<u8>,
    texts: Vec<u8>,
    area: u32,
    symbols: Vec<&'a str>,
) -> crate::link::Object<'a> {
    use crate::link::{self, Object, Section, Symbol};
    let mut object = Object::default();
    let mut code = Section::new(link::TEXT, code, 32);
    code.relocs = relocs;
    let zero = |size: u32| {
        let mut s = Section::new(link::BSS, Vec::new(), 32);
        s.size = size;
        s
    };
    let sections = [
        code,
        Section::new(link::RDATA, &m.data[..], 16),
        zero(m.storage),
        Section::new(link::RDATA, consts, 8),
        Section::new(link::RDATA, texts, 1),
        zero(8 * area),
    ];
    object.sections.extend(sections);
    // The fixed symbols name the sections after the code.
    for k in 0..CODE {
        object.symbols.push(Symbol {
            name: "",
            section: Some(k + 1),
            value: 0,
            public: false,
        });
    }
    object.symbols.push(Symbol {
        name: "",
        section: Some(0),
        value: 0,
        public: false,
    });
    for name in symbols {
        object.symbols.push(Symbol {
            name,
            section: None,
            value: 0,
            public: true,
        });
    }
    object
}

/// Collect the SIMD, sort and parallel kernels that the native generator selects.
pub(crate) fn fast_paths(m: &Module) -> Vec<&'static str> {
    let mut found = Vec::new();
    let mut local = vec![u32::MAX; m.regs.len()];
    let threaded = m
        .funcs
        .iter()
        .flat_map(|f| &f.ops)
        .any(|op| callback(op).is_some());
    for f in &m.funcs {
        let mut names = Vec::new();
        for &r in &f.params {
            local[r as usize] = names.len() as u32;
            names.push(r);
        }
        let mut ops = f.ops.clone();
        for op in &ops {
            let mut add = |r: Reg| {
                if local[r as usize] == u32::MAX {
                    local[r as usize] = names.len() as u32;
                    names.push(r);
                }
            };
            reads(op, &mut add);
            writes(op, &mut add);
        }
        vector::rewrite(
            &mut ops,
            names.len(),
            |r| local[r as usize] as usize,
            threaded,
        );
        for op in &ops {
            if let Op::Host { h, .. } = *op
                && matches!(
                    h,
                    Host::Vector(_)
                        | Host::Count8
                        | Host::Find8
                        | Host::Sum8
                        | Host::Sort(_)
                        | Host::Parts(_)
                )
            {
                let name = h.abi(false).0;
                if !found.contains(&name) {
                    found.push(name);
                }
            }
        }
        for r in names {
            local[r as usize] = u32::MAX;
        }
    }
    found.sort_unstable();
    found
}
