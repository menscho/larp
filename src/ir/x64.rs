//! Turn a register program into x64 machine code without an external compiler.
//!
//! Callees normally precede callers so we know which registers a call
//! changes. Allocate disjoint live segments together, with saves around
//! cold calls when that keeps a hot value out of the frame.
use super::asm::*;
use super::build::system::Sys;
use super::*;
use crate::link::{self, Object, Section, Symbol};
use crate::memory::HashMap;

static HOST: &[u8] = include_bytes!("host.obj");

/// A closed interval of instruction halves: 2k + 2 reads and 2k + 3 writes.
type Span = (u32, u32);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Loc {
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

const INT_ARGS: [u8; 7] = [RCX, RDX, 8, 9, 10, 11, RAX];
const INT_RETS: [u8; 7] = [RAX, RDX, RCX, 8, 9, 10, 11];
/// Registers that hold values, those that calls may change first. rax, rcx,
/// rdx and xmm0 to xmm2 stay free for single instructions.
const INTS: [u8; 12] = [8, 9, 10, 11, 6, 7, 3, 5, 12, 13, 14, 15];
const FLOATS: [u8; 13] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const HOST_CHANGES: u32 = 0x0f00 | 0x3f << 16;
const MAX_FRAME: u32 = 64 << 10;

/// The bit of a register in a change mask. Float registers follow at 16.
fn bit(l: Loc) -> u32 {
    match l {
        Loc::R(r) => 1 << r,
        Loc::X(x) => 1 << (16 + x),
        _ => 0,
    }
}
fn saved(l: Loc) -> bool {
    match l {
        Loc::R(r) => !matches!(r, 0..=2 | 8..=11),
        Loc::X(x) => x > 5,
        _ => false,
    }
}

struct Gen<'a> {
    m: &'a Module,
    a: Asm,
    /// Start of each function, and what a call to it changes.
    starts: Vec<usize>,
    changes: Vec<u32>,
    stack: Vec<u32>,
    calls: Vec<(usize, u32)>,
    /// Jumps to the trap with this number.
    traps: Vec<(u64, u64)>,
    consts: Vec<u8>,
    seen: HashMap<u64, u32>,
    area: u32,
    threaded: bool,
    symbols: Vec<&'static str>,
    popcnt: bool,
    // The current function.
    local: Vec<u32>,
    locs: Vec<Loc>,
    frame: u32,
    keep: Vec<Loc>,
    slots: u32,
}

// Symbols of the generated object, before the services by name.
const DATA: u32 = 0;
const STORAGE: u32 = 1;
const CONSTS: u32 = 2;
const TEXTS: u32 = 3;
const AREA: u32 = 4;
const CODE: u32 = 5;
const FIXED: u32 = 6;

fn callback(op: &Op) -> Option<usize> {
    if let Op::Host {
        h: Host::Sys(Sys::Parallel | Sys::Launch),
        args,
        ..
    } = op
        && let Src::K(f) = args[0]
    {
        Some(f as usize)
    } else {
        None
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
fn writes(op: &Op, mut f: impl FnMut(Reg)) {
    match op {
        Op::Set { d, .. }
        | Op::Un { d, .. }
        | Op::Cast { d, .. }
        | Op::Bin { d, .. }
        | Op::Load { d, .. }
        | Op::Addr { d, .. } => f(*d),
        Op::Call { d, .. } | Op::Host { d, .. } => d.iter().copied().for_each(f),
        _ => {}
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
fn target(op: &Op) -> Option<usize> {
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
fn join(ops: &mut [Op], names: usize, local: impl Fn(Reg) -> usize) -> Vec<u8> {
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

/// A product plus a displacement in one instruction. Only consume a
/// temporary with one definition and one use inside this block.
fn scaled(ops: &[Op], single: impl Fn(Reg) -> bool) -> Option<(Reg, Src, u8, i32, bool)> {
    let [
        Op::Bin {
            op: Bin::Mul,
            ty,
            d: tmp,
            a,
            b,
        },
        Op::Bin {
            op: Bin::Add,
            ty: out,
            d,
            a: Src::R(r),
            b: Src::K(k),
        },
        ..,
    ] = ops
    else {
        return None;
    };
    if tmp != r || ty != out || !matches!(ty, Ty::U(32 | 64) | Ty::I(64)) || !single(*tmp) {
        return None;
    }
    let (x, factor) = match (a, b) {
        (x, Src::K(k)) | (Src::K(k), x) => (*x, *k),
        _ => return None,
    };
    if !matches!(factor, 2 | 3 | 5 | 9) {
        return None;
    }
    Some((
        *d,
        x,
        (factor - 1).trailing_zeros() as u8,
        i32::try_from(*k as i64).ok()?,
        ty.bits() == 64,
    ))
}

// A private zeroed array of flags can use one bit per element. Restrict
// this to a single allocation with no escaping address or byte observers.
fn bit_array(ops: &[Op], bytes: u32) -> Option<Src> {
    if bytes < 4096 || !bytes.is_multiple_of(64) {
        return None;
    }
    let [
        Op::Addr {
            d,
            at: 0,
            data: false,
        },
        rest @ ..,
    ] = ops
    else {
        return None;
    };
    let p = Src::R(*d);
    for op in rest {
        let mut uses = 0;
        reads(op, |r| uses += usize::from(r == *d));
        writes(op, |r| {
            if r == *d {
                uses += 2
            }
        });
        match op {
            Op::Call { .. }
            | Op::Host {
                h: Host::Sys(_), ..
            }
            | Op::Addr { data: false, .. } => return None,
            Op::Load {
                ty: Ty::Bool, base, ..
            }
            | Op::Store {
                ty: Ty::Bool,
                base,
                v: Src::K(1),
                ..
            } if *base == p && uses == 1 => {}
            Op::Host {
                h: Host::Zero,
                args,
                ..
            } if matches!(&**args,[a,Src::K(n)] if *a==p && n.is_multiple_of(64)) && uses == 1 => {}
            Op::Host {
                h: Host::Count8,
                args,
                d: results,
            } if results.len() == 1
                && matches!(&**args,[a,Src::K(n),Src::K(0|1)] if *a==p && *n>0 && n.is_multiple_of(64))
                && uses == 1 => {}
            _ if uses == 0 => {}
            _ => return None,
        }
    }
    Some(p)
}

// If a set bit goes straight to the next iteration, look for the
// next clear bit in the same word. A full word skips to its last bit.
fn scan_flags(ops: &[Op], k: usize, i: Src, limit: u32) -> Option<usize> {
    let Op::Load { d, .. } = ops[k] else {
        return None;
    };
    let Op::Branch {
        op: Bin::Ne,
        ty: Ty::Bool,
        a: Src::R(x),
        b: Src::K(0),
        when: true,
        to,
    } = ops[k + 1]
    else {
        return None;
    };
    let end = to as usize;
    let [
        Op::Bin {
            op: Bin::Add,
            ty: Ty::U(64),
            d: r,
            a,
            b: Src::K(1),
        },
        Op::Branch {
            op: Bin::Lt,
            ty: Ty::U(64),
            a: y,
            b: Src::K(n),
            when: true,
            to: back,
        },
        ..,
    ] = &ops[end..]
    else {
        return None;
    };
    (x == d
        && i == Src::R(*r)
        && *a == i
        && *y == i
        && *n == u64::from(limit)
        && *back as usize == k)
        .then_some(end)
}

fn indexed_after(add: &Op, ops: &[Op]) -> bool {
    let Op::Bin { d, .. } = add else { return false };
    let op = match ops {
        [Op::Guard { .. }, op, ..] | [op, ..] => op,
        _ => return false,
    };
    matches!(op,Op::Load{i:Src::R(r),..} if r==d)
}

fn displacement(add: &Op, access: &mut Op, single: impl Fn(Reg) -> bool) -> Option<i32> {
    let Op::Bin {
        op: Bin::Add,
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
    let offset = i32::try_from(k.wrapping_mul(size(*ty)) as i64).ok()?;
    *i = Src::R(x);
    Some(offset)
}

fn rotation(ops: &[Op], single: impl Fn(Reg) -> bool) -> Option<Op> {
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

fn range(ops: &[Op], k: usize) -> Option<(Src, i32, i32, usize, bool)> {
    let [
        Op::Branch {
            op: Bin::Ge,
            ty: Ty::U(_),
            a,
            b: Src::K(lo),
            when: false,
            to,
        },
        Op::Branch {
            op: Bin::Le,
            ty: Ty::U(_),
            a: x,
            b: Src::K(hi),
            when,
            to: end,
        },
        ..,
    ] = ops
    else {
        return None;
    };
    if a != x
        || hi < lo
        || (if *when {
            *to as usize != k + 2
        } else {
            to != end
        })
    {
        return None;
    }
    Some((
        *a,
        i32::try_from(*lo).ok()?,
        i32::try_from(hi - lo).ok()?,
        *end as usize,
        *when,
    ))
}

#[derive(Clone, Copy)]
enum Arm {
    Shift(Src, u8),
    Lea(Src, u8, i32),
    Copy(Src),
}
impl Arm {
    fn parse(ops: &[Op], single: impl Fn(Reg) -> bool) -> Option<(Reg, Self)> {
        let ops = match ops {
            [rest @ .., Op::Set { d, s: Src::R(r) }] if d == r => rest,
            _ => ops,
        };
        match ops {
            [
                Op::Bin {
                    op: Bin::Shr,
                    ty: Ty::U(64),
                    d,
                    a,
                    b: Src::K(n @ 1..=63),
                },
            ] => Some((*d, Self::Shift(*a, *n as u8))),
            [Op::Set { d, s }] => Some((*d, Self::Copy(*s))),
            [_, _] => {
                let (d, x, scale, off, true) = scaled(ops, single)? else {
                    return None;
                };
                Some((d, Self::Lea(x, scale, off)))
            }
            _ => None,
        }
    }
}
impl Gen<'_> {
    // A branch around a single increment. Unsigned comparisons can
    // feed carry straight to the addition.
    fn increment(&mut self, branch: &Op, add: &Op) -> bool {
        let Op::Branch {
            op, ty, a, b, when, ..
        } = *branch
        else {
            return false;
        };
        let Op::Bin {
            op: Bin::Add,
            ty: Ty::U(64) | Ty::I(64),
            d,
            a: Src::R(r),
            b: Src::K(1),
        } = *add
        else {
            return false;
        };
        if r != d || ty.float() {
            return false;
        }
        let Loc::R(t) = self.at(d) else { return false };
        let c = if matches!(ty, Ty::U(_))
            && matches!((op, when), (Bin::Gt, false) | (Bin::Le, true))
            && matches!(b, Src::R(_))
        {
            self.compare(Bin::Lt, ty, b, a)
        } else {
            self.compare(op, ty, a, b) ^ u8::from(when)
        };
        if c == cc::B {
            self.a.alu_imm(true, Alu::Adc, Rm::Reg(t), 0);
        } else {
            self.a.lea(true, RAX, Rm::Mem(t, None, 1));
            self.a.cmov(c, t, Rm::Reg(RAX));
        }
        true
    }

    fn arm(&mut self, arm: Arm, t: u8) {
        match arm {
            Arm::Copy(x) => self.load(t, self.src(x)),
            Arm::Lea(x, scale, off) => {
                let x = self.int(x, t);
                self.a.lea(true, t, Rm::Mem(x, Some((x, scale)), off));
            }
            Arm::Shift(x, n) => {
                self.load(t, self.src(x));
                self.a.shift(true, Shift::Shr, t, Some(n));
            }
        }
    }

    // Both arms read their inputs at the branch. Compute into scratch
    // registers so neither arm can overwrite the other's inputs.
    fn select(
        &mut self,
        ops: &[Op],
        k: usize,
        incoming: &[u8],
        uses: &[u8],
        dead: &[bool],
    ) -> Option<usize> {
        let bit = if let Op::Bin {
            op: Bin::And,
            d,
            a,
            b: Src::K(1),
            ..
        } = ops[k]
        {
            Some((d, a))
        } else {
            None
        };
        let k = k + usize::from(bit.is_some());
        let Op::Branch {
            op,
            ty,
            a,
            b,
            when,
            to,
        } = ops[k]
        else {
            return None;
        };
        let alt = to as usize;
        if ty.float() || alt < k + 3 || alt > k + 5 || incoming[alt] != 1 {
            return None;
        }
        let Op::Jump { to } = ops[alt - 1] else {
            return None;
        };
        let end = to as usize;
        if end <= alt
            || end > alt + 3
            || incoming[k + 1..alt]
                .iter()
                .chain(&incoming[alt + 1..end])
                .any(|i| *i != 0)
        {
            return None;
        }
        let single = |r: Reg| uses[self.local[r as usize] as usize] == 17;
        let (d, left) = Arm::parse(&ops[k + 1..alt - 1], single)?;
        let (r, right) = Arm::parse(&ops[alt..end], single)?;
        if dead[k + 1]
            || dead[alt]
            || d != r
            || self.m.regs[d as usize].float()
            || !matches!(self.at(d), Loc::R(_) | Loc::S(_))
        {
            return None;
        }
        // Integer compares with a register on the left need at most rcx.
        if !matches!(self.src(a), Loc::R(_)) {
            return None;
        }
        let (d, end) = if let Some(Op::Set {
            d: out,
            s: Src::R(src),
        }) = ops.get(end)
            && *src == d
            && uses[self.local[d as usize] as usize] == 33
            && incoming[end] == 1
            && !dead[end]
        {
            (*out, end + 1)
        } else {
            (d, end)
        };
        let mut out = RAX;
        let c = if let Some((tmp, x)) = bit {
            if !matches!(left,Arm::Shift(v,1) if v==x)
                || !single(tmp)
                || a != Src::R(tmp)
                || b != Src::K(0)
                || !matches!(op, Bin::Eq | Bin::Ne)
            {
                return None;
            }
            self.arm(right, RDX);
            out = self.out(d);
            self.arm(left, out);
            if op == Bin::Eq { cc::AE } else { cc::B }
        } else {
            self.arm(left, RAX);
            self.arm(right, RDX);
            self.compare(op, ty, a, b)
        };
        self.a.cmov(c ^ u8::from(!when), out, Rm::Reg(RDX));
        self.done(d, out);
        Some(end)
    }

    fn symbol(&mut self, name: &'static str) -> u32 {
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
    fn at(&self, r: Reg) -> Loc {
        self.locs[self.local[r as usize] as usize]
    }
    fn src(&self, s: Src) -> Loc {
        match s {
            Src::R(r) => self.at(r),
            Src::K(k) => Loc::K(k),
        }
    }
    fn rm(&self, l: Loc) -> Rm {
        match l {
            Loc::R(r) | Loc::X(r) => Rm::Reg(r),
            Loc::S(s) => Rm::Mem(RSP, None, (32 + 8 * s) as i32),
            Loc::A(a) if self.threaded => Rm::Mem(RSP, None, (self.frame + 40 + 8 * a) as i32),
            Loc::A(a) => Rm::Sym(AREA, 8 * a as i32),
            Loc::K(_) | Loc::Gone => unreachable!(),
        }
    }

    // Integer operands.
    fn load(&mut self, d: u8, l: Loc) {
        match l {
            Loc::K(k) => self.a.imm(d, k),
            Loc::X(x) => self.a.float_bits(true, d, x),
            Loc::Gone => {}
            _ => self.a.load(d, self.rm(l)),
        }
    }
    /// The register that holds a value, or `tmp` after loading it there.
    fn int(&mut self, s: Src, tmp: u8) -> u8 {
        match self.src(s) {
            Loc::R(r) => r,
            l => {
                self.load(tmp, l);
                tmp
            }
        }
    }
    /// An operand to read in place. Constants go through `tmp`.
    fn operand(&mut self, s: Src, tmp: u8) -> Rm {
        match self.src(s) {
            Loc::K(k) => {
                self.a.imm(tmp, k);
                Rm::Reg(tmp)
            }
            l => self.rm(l),
        }
    }
    /// Where to compute an integer result: its register, or rax.
    fn out(&self, d: Reg) -> u8 {
        if let Loc::R(r) = self.at(d) { r } else { RAX }
    }
    fn done(&mut self, d: Reg, from: u8) {
        match self.at(d) {
            Loc::R(r) => self.a.load(r, Rm::Reg(from)),
            Loc::S(_) => self.a.store(self.rm(self.at(d)), from),
            _ => {}
        }
    }
    fn small(&self, s: Src) -> Option<i32> {
        match s {
            Src::K(k) => i32::try_from(k as i64).ok(),
            Src::R(_) => None,
        }
    }

    // Float operands.
    fn constant(&mut self, bits: u64) -> Rm {
        let consts = &mut self.consts;
        let at = *self.seen.entry(bits).or_insert_with(|| {
            consts.extend_from_slice(&bits.to_le_bytes());
            consts.len() as u32 - 8
        });
        Rm::Sym(CONSTS, at as i32)
    }
    fn load_float(&mut self, f: u8, d: u8, l: Loc) {
        match l {
            Loc::K(0) => self.a.bits(0x57, d, d),
            Loc::K(k) => {
                let c = self.constant(k);
                self.a.load_float(f, d, c);
            }
            Loc::R(r) => self.a.bits_float(d, r),
            Loc::Gone => {}
            _ => self.a.load_float(f, d, self.rm(l)),
        }
    }
    fn float(&mut self, f: u8, s: Src, tmp: u8) -> u8 {
        match self.src(s) {
            Loc::X(x) => x,
            l => {
                self.load_float(f, tmp, l);
                tmp
            }
        }
    }
    fn float_operand(&mut self, s: Src) -> Rm {
        match self.src(s) {
            Loc::K(k) => self.constant(k),
            l => self.rm(l),
        }
    }
    fn float_out(&self, d: Reg) -> u8 {
        if let Loc::X(x) = self.at(d) { x } else { 0 }
    }
    fn float_done(&mut self, f: u8, d: Reg, from: u8) {
        match self.at(d) {
            Loc::X(x) => self.a.load_float(f, x, Rm::Reg(from)),
            Loc::S(_) => self.a.store_float(f, self.rm(self.at(d)), from),
            _ => {}
        }
    }

    /// Copy several values at once, as if all sources were read first.
    fn copy(&mut self, moves: &[(Loc, Loc)]) {
        let mut regs: Vec<(Loc, Loc)> = Vec::new();
        let (mut late, mut wide) = (Vec::new(), Vec::new());
        for &(d, s) in moves {
            match (d, s) {
                (Loc::Gone, _) | (_, Loc::Gone) => {}
                _ if d == s => {}
                (Loc::S(_) | Loc::A(_), Loc::R(r)) => self.a.store(self.rm(d), r),
                (Loc::S(_) | Loc::A(_), Loc::X(x)) => self.a.store_float(0xf2, self.rm(d), x),
                (Loc::S(_) | Loc::A(_), _) => wide.push((d, s)),
                (Loc::R(_), Loc::R(_)) | (Loc::X(_), Loc::X(_)) => regs.push((d, s)),
                _ => late.push((d, s)),
            }
        }
        // Memory to memory needs rax, which is free on one side of a call.
        let busy = moves.iter().any(|m| m.1 == Loc::R(RAX));
        let through = |g: &mut Self| {
            for &(d, s) in &wide {
                g.load(RAX, s);
                g.a.store(g.rm(d), RAX);
            }
        };
        if !busy {
            through(self);
        }
        while !regs.is_empty() {
            if let Some(i) = regs.iter().position(|m| !regs.iter().any(|n| n.1 == m.0)) {
                match regs.swap_remove(i) {
                    (Loc::R(d), Loc::R(s)) => self.a.load(d, Rm::Reg(s)),
                    (Loc::X(d), Loc::X(s)) => self.a.load_float(0xf2, d, Rm::Reg(s)),
                    _ => unreachable!(),
                }
                continue;
            }
            // Only cycles remain. A swap settles one member of a cycle.
            let (d, s) = regs.swap_remove(0);
            match (d, s) {
                (Loc::R(d), Loc::R(s)) => self.a.swap(d, s),
                (Loc::X(d), Loc::X(s)) => {
                    for (x, y) in [(d, s), (s, d), (d, s)] {
                        self.a.bits(0x57, x, y);
                    }
                }
                _ => unreachable!(),
            }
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
            match d {
                Loc::R(r) => self.load(r, s),
                Loc::X(x) => self.load_float(0xf2, x, s),
                _ => unreachable!(),
            }
        }
    }

    /// Set the flags from a comparison and return its condition. Equality of
    /// floats also needs the parity flag, which the caller handles.
    fn compare(&mut self, op: Bin, ty: Ty, a: Src, b: Src) -> u8 {
        if let Ty::F(n) = ty {
            let f = if n == 64 { 0xf2 } else { 0xf3 };
            // Unordered operands set the carry flag, so test for "above".
            let (a, b, c) = match op {
                Bin::Gt => (a, b, cc::A),
                Bin::Ge => (a, b, cc::AE),
                Bin::Lt => (b, a, cc::A),
                Bin::Le => (b, a, cc::AE),
                Bin::Ne => (a, b, cc::NE),
                _ => (a, b, cc::E),
            };
            let x = self.float(f, a, 0);
            let y = self.float_operand(b);
            self.a.compare_float(f, x, y);
            return c;
        }
        let (a, b, op) = if matches!(a, Src::K(_)) {
            let mirrored = match op {
                Bin::Lt => Bin::Gt,
                Bin::Le => Bin::Ge,
                Bin::Gt => Bin::Lt,
                Bin::Ge => Bin::Le,
                same => same,
            };
            (b, a, mirrored)
        } else {
            (a, b, op)
        };
        if let Some(k) = self.small(b) {
            match self.src(a) {
                Loc::R(r) if k == 0 => self.a.test(r, r),
                Loc::K(v) => {
                    self.a.imm(RAX, v);
                    self.a.alu_imm(true, Alu::Cmp, Rm::Reg(RAX), k);
                }
                l => self.a.alu_imm(true, Alu::Cmp, self.rm(l), k),
            }
        } else {
            let x = self.int(a, RAX);
            let y = self.operand(b, RCX);
            self.a.alu(true, Alu::Cmp, x, y);
        }
        Self::condition(op, ty)
    }
    fn condition(op: Bin, ty: Ty) -> u8 {
        let signed = matches!(ty, Ty::I(_));
        match op {
            Bin::Eq => cc::E,
            Bin::Ne => cc::NE,
            Bin::Lt if signed => cc::L,
            Bin::Le if signed => cc::LE,
            Bin::Gt if signed => cc::G,
            Bin::Ge if signed => cc::GE,
            Bin::Lt => cc::B,
            Bin::Le => cc::BE,
            Bin::Gt => cc::A,
            _ => cc::AE,
        }
    }
    /// Jumps that are taken when the comparison equals `when`.
    fn test(&mut self, op: Bin, ty: Ty, a: Src, b: Src, when: bool) -> Vec<usize> {
        let c = self.compare(op, ty, a, b);
        if !ty.float() || !matches!(op, Bin::Eq | Bin::Ne) {
            return vec![self.a.branch(if when { c } else { c ^ 1 })];
        }
        if (op == Bin::Ne) == when {
            // Different or unordered.
            return vec![self.a.branch(cc::P), self.a.branch(cc::NE)];
        }
        let skip = self.a.branch(cc::P);
        let hit = self.a.branch(cc::E);
        self.a.here(skip);
        vec![hit]
    }

    fn bin(&mut self, op: Bin, ty: Ty, d: Reg, a: Src, b: Src) {
        if op.compares() {
            let c = self.compare(op, ty, a, b);
            if ty.float() && matches!(op, Bin::Eq | Bin::Ne) {
                let (parity, join) = if op == Bin::Eq {
                    (cc::NP, Alu::And)
                } else {
                    (cc::P, Alu::Or)
                };
                self.a.setcc(c, RAX);
                self.a.setcc(parity, RCX);
                self.a.alu(false, join, RAX, Rm::Reg(RCX));
            } else {
                self.a.setcc(c, RAX);
            }
            let t = self.out(d);
            self.a.extend(t, Rm::Reg(RAX), 8, false);
            return self.done(d, t);
        }
        if let Ty::F(n) = ty {
            return self.float_bin(op, if n == 64 { 0xf2 } else { 0xf3 }, d, a, b);
        }
        let (bits, signed) = (ty.bits(), matches!(ty, Ty::I(_)));
        let wide = bits == 64;
        // A constant goes last where the order does not matter.
        let free = !matches!(op, Bin::Sub | Bin::Div | Bin::Rem | Bin::Shl | Bin::Shr);
        let (a, b) = if free && matches!(a, Src::K(_)) {
            (b, a)
        } else {
            (a, b)
        };
        match op {
            Bin::Div | Bin::Rem => return self.divide(op, ty, d, a, b),
            Bin::Shl | Bin::Shr => {
                let shift = match op {
                    Bin::Shl => Shift::Shl,
                    _ if signed => Shift::Sar,
                    _ => Shift::Shr,
                };
                // Canonical values shift right as 64-bit numbers.
                let whole = wide || op == Bin::Shr;
                let mut t = self.out(d);
                if let Src::K(n) = b {
                    let l = self.src(a);
                    self.load(t, l);
                    self.a.shift(whole, shift, t, Some(n as u8 & 63));
                } else {
                    let n = self.src(b);
                    self.load(RCX, n);
                    t = if n == Loc::R(t) { RAX } else { t };
                    let l = self.src(a);
                    self.load(t, l);
                    self.a.shift(whole, shift, t, None);
                }
                if op == Bin::Shl && !wide && (bits < 32 || signed) {
                    self.a.extend(t, Rm::Reg(t), bits, signed);
                }
                return self.done(d, t);
            }
            Bin::Min | Bin::Max => {
                let y = self.int(b, RCX);
                let mut t = self.out(d);
                let mut x = self.src(a);
                let mut y = y;
                if t == y {
                    if let Loc::R(r) = x {
                        (x, y) = (Loc::R(y), r);
                    } else {
                        t = RAX;
                    }
                }
                self.load(t, x);
                self.a.alu(true, Alu::Cmp, t, Rm::Reg(y));
                let c = match (op, signed) {
                    (Bin::Min, true) => cc::G,
                    (Bin::Min, false) => cc::A,
                    (_, true) => cc::L,
                    _ => cc::B,
                };
                self.a.cmov(c, t, Rm::Reg(y));
                return self.done(d, t);
            }
            _ => {}
        }
        // Bitwise results of canonical operands are canonical already.
        let logic = matches!(op, Bin::And | Bin::Or | Bin::Xor);
        let whole = wide || logic && signed;
        let t = self.out(d);
        let imm = self.small(b);
        let x = self.src(a);
        match (op, x, self.src(b), imm) {
            (Bin::Add, Loc::R(x), Loc::R(y), _) if x != t && y != t => {
                self.a.lea(whole, t, Rm::Mem(x, Some((y, 0)), 0));
            }
            (Bin::Add, Loc::R(x), _, Some(k)) if x != t => {
                self.a.lea(whole, t, Rm::Mem(x, None, k))
            }
            (Bin::Sub, Loc::R(x), _, Some(k)) if x != t && k != i32::MIN => {
                self.a.lea(whole, t, Rm::Mem(x, None, -k));
            }
            (Bin::Mul, _, Loc::K(k), _) if k.is_power_of_two() => {
                self.load(t, x);
                self.a
                    .shift(whole, Shift::Shl, t, Some(k.trailing_zeros() as u8));
            }
            (Bin::Mul, Loc::R(x), Loc::K(k @ (3 | 5 | 9)), _) => {
                self.a.lea(
                    whole,
                    t,
                    Rm::Mem(x, Some((x, (k - 1).trailing_zeros() as u8)), 0),
                );
            }
            (Bin::Mul, Loc::R(_) | Loc::S(_), _, Some(k)) => {
                let x = self.rm(x);
                self.a.imul_imm(whole, t, x, k);
            }
            _ => {
                let alu = match op {
                    Bin::Add => Some(Alu::Add),
                    Bin::Sub => Some(Alu::Sub),
                    Bin::And => Some(Alu::And),
                    Bin::Or => Some(Alu::Or),
                    Bin::Xor => Some(Alu::Xor),
                    _ => None,
                };
                // Update a frame slot in place.
                if let (Some(alu), Loc::S(_), true) = (alu, x, (whole || logic) && self.at(d) == x)
                {
                    let place = self.rm(x);
                    if let Some(k) = imm {
                        self.a.alu_imm(true, alu, place, k);
                    } else {
                        let y = self.int(b, RCX);
                        self.a.alu_to(alu, place, y);
                    }
                    return;
                }
                let (mut x, mut y, mut t) = (x, self.src(b), t);
                if y == Loc::R(t) && x != y {
                    if free && matches!(x, Loc::R(_)) {
                        (x, y) = (y, x);
                    } else {
                        t = RAX;
                    }
                }
                if let (Some(k), Some(alu)) = (imm, alu) {
                    self.load(t, x);
                    self.a.alu_imm(whole, alu, Rm::Reg(t), k);
                } else {
                    let y = if let Loc::K(k) = y {
                        self.a.imm(RCX, k);
                        Rm::Reg(RCX)
                    } else {
                        self.rm(y)
                    };
                    self.load(t, x);
                    match alu {
                        Some(alu) => self.a.alu(whole, alu, t, y),
                        None => self.a.imul(whole, t, y),
                    }
                }
                if !whole && !logic && (bits < 32 || signed) {
                    self.a.extend(t, Rm::Reg(t), bits, signed);
                }
                return self.done(d, t);
            }
        }
        if !whole && !logic && (bits < 32 || signed) {
            self.a.extend(t, Rm::Reg(t), bits, signed);
        }
        self.done(d, t);
    }

    fn divide(&mut self, op: Bin, ty: Ty, d: Reg, a: Src, b: Src) {
        let (bits, signed) = (ty.bits(), matches!(ty, Ty::I(_)));
        if let (Src::K(k), Src::R(_)) = (b, a) {
            let by = if signed { (k as i64).unsigned_abs() } else { k };
            if by > 1 && by <= 1 << 63 {
                return self.divide_by(op, d, a, by, signed.then_some((k as i64) < 0), bits);
            }
        }
        let wide = bits == 64;
        let y = self.operand(b, RCX);
        let x = self.src(a);
        self.load(RAX, x);
        if signed {
            self.a.sign(wide);
        } else {
            self.a.alu(false, Alu::Xor, RDX, Rm::Reg(RDX));
        }
        self.a.unary(wide, if signed { 7 } else { 6 }, y);
        let from = if op == Bin::Div { RAX } else { RDX };
        if signed && !wide {
            let t = self.out(d);
            self.a.extend(t, Rm::Reg(from), bits, true);
            return self.done(d, t);
        }
        self.done(d, from);
    }

    /// Multiply by a scaled reciprocal. `negative` is set for signed types.
    fn divide_by(&mut self, op: Bin, d: Reg, a: Src, by: u64, negative: Option<bool>, bits: u8) {
        let x = self.operand(a, RCX);
        let power = by.is_power_of_two();
        let k = by.trailing_zeros() as u8;
        if negative.is_none() && power {
            let t = self.out(d);
            self.a.load(t, x);
            if op == Bin::Div {
                self.a.shift(true, Shift::Shr, t, Some(k));
            } else if let Ok(mask) = i32::try_from(by - 1) {
                self.a.alu_imm(false, Alu::And, Rm::Reg(t), mask);
            } else {
                self.a.shift(true, Shift::Shl, t, Some(64 - k));
                self.a.shift(true, Shift::Shr, t, Some(64 - k));
            }
            return self.done(d, t);
        }
        if negative.is_some() && power {
            // Round toward zero by adding by - 1 to negative values.
            self.a.load(RDX, x);
            self.a.shift(true, Shift::Sar, RDX, Some(63));
            self.a.shift(true, Shift::Shr, RDX, Some(64 - k));
            self.a.alu(true, Alu::Add, RDX, x);
            self.a.shift(true, Shift::Sar, RDX, Some(k));
        } else {
            if negative.is_some() {
                self.a.load(RCX, x);
                self.a.shift(true, Shift::Sar, RCX, Some(63));
                self.a.load(RAX, x);
                self.a.alu(true, Alu::Xor, RAX, Rm::Reg(RCX));
                self.a.alu(true, Alu::Sub, RAX, Rm::Reg(RCX));
            }
            // With 2^s <= by, m = 2^(64+s) / by + 1 is exact when m * by
            // exceeds 2^(64+s) by at most 2^s, and always below 2^63.
            let s = if bits <= 32 { 0 } else { by.ilog2() };
            let scale = 1u128 << (64 + s);
            let m = scale / u128::from(by) + 1;
            let near = m * u128::from(by) - scale <= 1 << s;
            let simple = bits <= 32 || negative.is_some() || near;
            if simple {
                // rax already holds the magnitude of a signed value.
                let magnitude = negative.is_some();
                self.a.imm(if magnitude { RDX } else { RAX }, m as u64);
                self.a
                    .unary(true, 4, if magnitude { Rm::Reg(RDX) } else { x });
                self.a.shift(true, Shift::Shr, RDX, Some(s as u8));
            } else {
                // One more bit of precision, added back without overflow.
                let m = (1u128 << (64 + s + 1)) / u128::from(by) + 1;
                self.a.imm(RAX, m as u64);
                self.a.unary(true, 4, x);
                self.a.load(RAX, x);
                self.a.alu(true, Alu::Sub, RAX, Rm::Reg(RDX));
                self.a.shift(true, Shift::Shr, RAX, Some(1));
                self.a.alu(true, Alu::Add, RDX, Rm::Reg(RAX));
                self.a.shift(true, Shift::Shr, RDX, Some(s as u8));
            }
            if negative.is_some() {
                self.a.alu(true, Alu::Xor, RDX, Rm::Reg(RCX));
                self.a.alu(true, Alu::Sub, RDX, Rm::Reg(RCX));
            }
        }
        if op == Bin::Div {
            if negative == Some(true) {
                self.a.unary(true, 3, Rm::Reg(RDX));
            }
            return self.done(d, RDX);
        }
        // The remainder does not depend on the divisor's sign.
        if let Ok(by) = i32::try_from(by) {
            self.a.imul_imm(true, RAX, Rm::Reg(RDX), by);
        } else {
            self.a.imm(RAX, by);
            self.a.imul(true, RAX, Rm::Reg(RDX));
        }
        self.a.load(RDX, x);
        self.a.alu(true, Alu::Sub, RDX, Rm::Reg(RAX));
        self.done(d, RDX);
    }

    fn float_bin(&mut self, op: Bin, f: u8, d: Reg, a: Src, b: Src) {
        if matches!(op, Bin::Min | Bin::Max) {
            let x = self.float(f, a, 2);
            let y = self.float(f, b, 1);
            let pick = if op == Bin::Min { 0x5d } else { 0x5f };
            self.a.compare_float(f, x, Rm::Reg(y));
            let odd = self.a.branch(cc::P);
            // Each order returns its second operand for equal values, so
            // combining the bits of both settles the sign of zero.
            self.a.load_float(f, 0, Rm::Reg(x));
            self.a.sse(f, pick, 0, Rm::Reg(y));
            self.a.load_float(f, 1, Rm::Reg(y));
            self.a.sse(f, pick, 1, Rm::Reg(x));
            self.a.bits(if op == Bin::Min { 0x56 } else { 0x54 }, 0, 1);
            let end = self.a.jump();
            // One is NaN: take the other.
            self.a.here(odd);
            self.a.load_float(f, 0, Rm::Reg(y));
            self.a.compare_float(f, x, Rm::Reg(x));
            let done = self.a.branch(cc::P);
            self.a.load_float(f, 0, Rm::Reg(x));
            self.a.here(done);
            self.a.here(end);
            return self.float_done(f, d, 0);
        }
        let code = match op {
            Bin::Add => 0x58,
            Bin::Mul => 0x59,
            Bin::Sub => 0x5c,
            _ => 0x5e,
        };
        let (mut a, mut b) = (a, b);
        let t = self.float_out(d);
        if self.src(b) == Loc::X(t) && matches!(op, Bin::Add | Bin::Mul) {
            (a, b) = (b, a);
        }
        let t = if self.src(b) == Loc::X(t) && self.src(a) != Loc::X(t) {
            0
        } else {
            t
        };
        let x = self.src(a);
        let y = self.float_operand(b);
        self.load_float(f, t, x);
        self.a.sse(f, code, t, y);
        self.float_done(f, d, t);
    }

    fn un(&mut self, op: Un, ty: Ty, d: Reg, a: Src) {
        let (bits, signed) = (ty.bits(), matches!(ty, Ty::I(_)));
        if let Ty::F(n) = ty {
            let f = if n == 64 { 0xf2 } else { 0xf3 };
            let x = self.float(f, a, 0);
            let t = self.float_out(d);
            if op == Un::Sqrt {
                self.a.sse(f, 0x51, t, Rm::Reg(x));
                return self.float_done(f, d, t);
            }
            // Flip or clear the sign bit.
            let sign = 1u64 << (n - 1);
            let neg = op == Un::Neg;
            self.a.imm(RAX, if neg { sign } else { sign - 1 });
            self.a.bits_float(1, RAX);
            self.a.load_float(f, t, Rm::Reg(x));
            self.a.bits(if neg { 0x57 } else { 0x54 }, t, 1);
            return self.float_done(f, d, t);
        }
        let t = self.out(d);
        if matches!(op, Un::Neg | Un::Not) {
            let l = self.src(a);
            self.load(t, l);
            if ty == Ty::Bool {
                self.a.alu_imm(false, Alu::Xor, Rm::Reg(t), 1);
            } else {
                self.a
                    .unary(true, if op == Un::Neg { 3 } else { 2 }, Rm::Reg(t));
                if bits < 64 {
                    self.a.extend(t, Rm::Reg(t), bits, signed);
                }
            }
            return self.done(d, t);
        }
        let x = self.operand(a, RCX);
        if op == Un::Abs {
            self.a.load(RAX, x);
            self.a.unary(true, 3, Rm::Reg(RAX));
            self.a.cmov(cc::S, RAX, x);
            if bits < 64 {
                self.a.extend(RAX, Rm::Reg(RAX), bits, signed);
            }
            return self.done(d, RAX);
        }
        // Count over the value's own bits, without its sign extension.
        self.a.extend(RDX, x, bits, false);
        match op {
            Un::Ctz => {
                self.a.imm(RCX, bits.into());
                self.a.scan(0xbc, RAX, Rm::Reg(RDX));
                self.a.cmov(cc::E, RAX, Rm::Reg(RCX));
            }
            Un::Clz => {
                self.a.imm(RCX, u64::MAX);
                self.a.scan(0xbd, RAX, Rm::Reg(RDX));
                self.a.cmov(cc::E, RAX, Rm::Reg(RCX));
                self.a.unary(true, 3, Rm::Reg(RAX));
                self.a
                    .alu_imm(true, Alu::Add, Rm::Reg(RAX), i32::from(bits) - 1);
            }
            _ => self.count_bits(),
        }
        self.done(d, RAX);
    }
    fn count_bits(&mut self) {
        if self.popcnt {
            self.a.popcnt(RAX, Rm::Reg(RDX));
        } else {
            // Add neighboring fields of 1, 2 and 4 bits, then all bytes.
            let mask = |g: &mut Self, r: u8, m: u64| {
                g.a.imm(RCX, m);
                g.a.alu(true, Alu::And, r, Rm::Reg(RCX));
            };
            self.a.load(RAX, Rm::Reg(RDX));
            self.a.shift(true, Shift::Shr, RAX, Some(1));
            mask(self, RAX, 0x5555_5555_5555_5555);
            self.a.alu(true, Alu::Sub, RDX, Rm::Reg(RAX));
            self.a.load(RAX, Rm::Reg(RDX));
            self.a.shift(true, Shift::Shr, RDX, Some(2));
            mask(self, RAX, 0x3333_3333_3333_3333);
            mask(self, RDX, 0x3333_3333_3333_3333);
            self.a.alu(true, Alu::Add, RDX, Rm::Reg(RAX));
            self.a.load(RAX, Rm::Reg(RDX));
            self.a.shift(true, Shift::Shr, RAX, Some(4));
            self.a.alu(true, Alu::Add, RAX, Rm::Reg(RDX));
            mask(self, RAX, 0x0f0f_0f0f_0f0f_0f0f);
            self.a.imm(RCX, 0x0101_0101_0101_0101);
            self.a.imul(true, RAX, Rm::Reg(RCX));
            self.a.shift(true, Shift::Shr, RAX, Some(56));
        }
    }

    fn flag_word(&mut self, base: Src, i: Src) -> Rm {
        let b = self.int(base, RDX);
        self.load(RCX, self.src(i));
        self.a.load(RAX, Rm::Reg(RCX));
        self.a.shift(true, Shift::Shr, RAX, Some(6));
        Rm::Mem(b, Some((RAX, 3)), 0)
    }

    fn set_bit(&mut self, base: Src, i: Src) {
        let mem = self.flag_word(base, i);
        // RDX can hold a spilled base. Use the memory bit instruction there.
        if !matches!(self.src(base), Loc::R(_)) {
            self.a.bit_set(Rm::Mem(RDX, None, 0), RCX);
        } else {
            self.a.imm(RDX, 1);
            self.a.shift(true, Shift::Shl, RDX, None);
            self.a.alu_to(Alu::Or, mem, RDX);
        }
    }

    // For stride s <= 64 the pattern repeats every s words. Fill
    // the partial first word once, then reuse each mask to the end.
    fn mark_bits(&mut self, base: u8, i: u8, step: u8, limit: i32) -> [usize; 3] {
        self.a.alu_imm(true, Alu::Cmp, Rm::Reg(step), 64);
        let big = self.a.branch(cc::A);
        self.a.test(step, step);
        let zero = self.a.branch(cc::E);
        let mask = |a: &mut Asm, end: u8| {
            a.load(end, Rm::Reg(i));
            a.alu_imm(true, Alu::Or, Rm::Reg(end), 63);
            a.imm(RAX, 0);
            let start = a.code.len();
            a.bit_set(Rm::Reg(RAX), i);
            a.alu(true, Alu::Add, i, Rm::Reg(step));
            a.alu(true, Alu::Cmp, i, Rm::Reg(end));
            a.back(cc::BE, start);
            a.shift(true, Shift::Shr, end, Some(6));
        };
        mask(&mut self.a, RDX);
        self.a
            .alu_to(Alu::Or, Rm::Mem(base, Some((RDX, 3)), 0), RAX);
        self.a.lea(true, RDX, Rm::Mem(RDX, Some((step, 0)), 1));
        self.a.shift(true, Shift::Shl, RDX, Some(6));
        self.a.alu_imm(true, Alu::Cmp, Rm::Reg(i), limit);
        let done = self.a.branch(cc::AE);
        let outer = self.a.code.len();
        mask(&mut self.a, RCX);
        let inner = self.a.code.len();
        self.a
            .alu_to(Alu::Or, Rm::Mem(base, Some((RCX, 3)), 0), RAX);
        self.a.alu(true, Alu::Add, RCX, Rm::Reg(step));
        self.a.alu_imm(true, Alu::Cmp, Rm::Reg(RCX), limit / 64);
        self.a.back(cc::B, inner);
        self.a.alu_imm(true, Alu::Cmp, Rm::Reg(i), limit);
        let tail = self.a.branch(cc::AE);
        self.a.alu(true, Alu::Cmp, i, Rm::Reg(RDX));
        self.a.back(cc::B, outer);
        let end = self.a.jump();
        self.a.here(zero);
        self.a.here(big);
        [done, tail, end]
    }

    fn count_flags(&mut self, args: &[Src], d: Reg) {
        let [base, Src::K(n), Src::K(value)] = args else {
            unreachable!()
        };
        // The original host call already reserves volatile registers.
        self.load(10, self.src(*base));
        self.a.imm(8, 0);
        self.a.imm(9, 0);
        let top = self.a.code.len();
        self.a.load(RDX, Rm::Mem(10, Some((8, 0)), 0));
        self.count_bits();
        self.a.alu(true, Alu::Add, 9, Rm::Reg(RAX));
        self.a.alu_imm(true, Alu::Add, Rm::Reg(8), 8);
        self.a.alu_imm(true, Alu::Cmp, Rm::Reg(8), (*n / 8) as i32);
        let back = self.a.branch(cc::B);
        self.a.point(back, top);
        if *value == 0 {
            self.a.imm(RAX, *n);
            self.a.alu(true, Alu::Sub, RAX, Rm::Reg(9));
            self.done(d, RAX);
        } else {
            self.done(d, 9);
        }
    }

    fn cast(&mut self, from: Ty, to: Ty, d: Reg, a: Src) {
        let (bits, signed) = (to.bits(), matches!(to, Ty::I(_)));
        let prefix = |t: Ty| if t == Ty::F(64) { 0xf2 } else { 0xf3 };
        let f = prefix(if from.float() { from } else { to });
        match (from.float(), to) {
            (true, Ty::F(_)) => {
                let x = self.float(f, a, 0);
                if from == to {
                    return self.float_done(f, d, x);
                }
                let t = self.float_out(d);
                self.a.sse(f, 0x5a, t, Rm::Reg(x));
                self.float_done(prefix(to), d, t);
            }
            (true, Ty::Bool) => {
                self.bin(Bin::Ne, from, d, a, Src::K(0));
            }
            (true, _) => {
                let x = self.float(f, a, 0);
                self.a.float_to_int(f, RAX, Rm::Reg(x));
                if to == U64 {
                    // Values from 2^63 up convert after moving them down.
                    let edge = if f == 0xf2 {
                        0x43e0 << 48
                    } else {
                        0x5f00 << 16
                    };
                    let edge = self.constant(edge);
                    self.a.compare_float(f, x, edge);
                    let end = self.a.branch(cc::B);
                    self.a.load_float(f, 1, Rm::Reg(x));
                    self.a.sse(f, 0x5c, 1, edge);
                    self.a.float_to_int(f, RAX, Rm::Reg(1));
                    self.a.imm(RCX, 1 << 63);
                    self.a.alu(true, Alu::Xor, RAX, Rm::Reg(RCX));
                    self.a.here(end);
                } else if bits < 64 {
                    self.a.extend(RAX, Rm::Reg(RAX), bits, signed);
                }
                self.done(d, RAX);
            }
            (_, Ty::F(_)) => {
                let t = self.float_out(d);
                let x = self.int(a, RAX);
                // The conversion keeps the upper half, a false dependency.
                self.a.bits(0x57, t, t);
                if from != U64 {
                    self.a.int_to_float(f, t, Rm::Reg(x));
                } else {
                    self.a.test(x, x);
                    let high = self.a.branch(cc::S);
                    self.a.int_to_float(f, t, Rm::Reg(x));
                    let end = self.a.jump();
                    self.a.here(high);
                    // Halve, keep the lost bit for rounding, then double.
                    self.a.load(RCX, Rm::Reg(x));
                    self.a.load(RDX, Rm::Reg(x));
                    self.a.shift(true, Shift::Shr, RCX, Some(1));
                    self.a.alu_imm(false, Alu::And, Rm::Reg(RDX), 1);
                    self.a.alu(true, Alu::Or, RCX, Rm::Reg(RDX));
                    self.a.int_to_float(f, t, Rm::Reg(RCX));
                    self.a.sse(f, 0x58, t, Rm::Reg(t));
                    self.a.here(end);
                }
                self.float_done(f, d, t);
            }
            (_, Ty::Bool) => self.bin(Bin::Ne, from, d, a, Src::K(0)),
            _ => {
                let fits = bits == 64
                    || match (from, to) {
                        (Ty::Bool, _) => true,
                        (Ty::U(n), Ty::U(m)) | (Ty::I(n), Ty::I(m)) => n <= m,
                        (Ty::U(n), Ty::I(m)) => n < m,
                        _ => false,
                    };
                let t = self.out(d);
                match self.src(a) {
                    Loc::K(k) => self.a.imm(t, extend(to, k)),
                    l if fits => self.load(t, l),
                    l => self.a.extend(t, self.rm(l), bits, signed),
                }
                self.done(d, t);
            }
        }
    }

    /// base + i * size + displacement.
    fn memory(&mut self, ty: Ty, base: Src, i: Src, off: i32) -> Rm {
        let (t, u) = (RCX, RDX);
        let n = size(ty);
        let b = self.int(base, t);
        match i {
            Src::K(k) => match i32::try_from(k.wrapping_mul(n)) {
                Ok(at) => Rm::Mem(b, None, at),
                Err(_) => {
                    self.a.imm(u, k.wrapping_mul(n));
                    Rm::Mem(b, Some((u, 0)), 0)
                }
            },
            Src::R(_) => Rm::Mem(b, Some((self.int(i, u), n.trailing_zeros() as u8)), off),
        }
    }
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
            Host::Parse(ty) => {
                extra.push(ty.bits().into());
                ["host_parse_u", "host_parse_i", "host_parse_f"][kind(ty) as usize]
            }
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
            Host::Copy => "host_copy",
            Host::Equal => "host_equal",
            Host::Dict => "host_dict",
            Host::Slot => "host_slot",
            Host::Key => "host_key",
            Host::Cut => "host_cut",
            Host::Utf8 => "host_utf8",
            Host::Hex => "host_hex",
            Host::Flush => "host_flush",
            Host::Sys(s) => s.symbol(),
        };
        (name, extra)
    }
}

impl Gen<'_> {
    fn host(&mut self, h: Host, args: &[Src], d: &[Reg]) {
        let private = self.threaded && matches!(h, Host::Parse(_) | Host::Cut);
        let (name, extra) = h.abi(private);
        let moves: Vec<_> = args
            .iter()
            .map(|s| self.src(*s))
            .chain(extra.into_iter().map(Loc::K))
            .enumerate()
            .map(|(i, l)| {
                (
                    if i < 4 {
                        Loc::R(INT_ARGS[i])
                    } else {
                        Loc::S(i as u32 - 4)
                    },
                    l,
                )
            })
            .collect();
        if let Host::Sys(Sys::Parallel | Sys::Launch) = h
            && let Src::K(f) = args[0]
        {
            // A u64 -> u64 function already uses Windows RCX/RAX and preserves
            // all nonvolatile registers. Pass its entry point directly.
            self.copy(&moves[1..]);
            self.a
                .lea(true, RCX, Rm::Sym(CODE, self.starts[f as usize] as i32));
        } else {
            self.copy(&moves);
        }
        if private {
            self.a.lea(true, RAX, self.rm(Loc::S(1)));
            self.a.store(self.rm(Loc::S(0)), RAX);
        }
        let f = self.symbol(name);
        self.a.call_symbol(f);
        let more = self.symbol("host_more");
        for (i, d) in d.iter().enumerate() {
            if private && i == 1 {
                self.copy(&[(self.at(*d), Loc::S(1))]);
                continue;
            }
            match (i, self.at(*d)) {
                (_, Loc::Gone) => {}
                (0, Loc::X(x)) => self.a.bits_float(x, RAX),
                (0, _) => self.done(*d, RAX),
                (_, Loc::R(r)) => self.a.load(r, Rm::Sym(more, 8 * (i as i32 - 1))),
                (_, Loc::X(x)) => self
                    .a
                    .load_float(0xf2, x, Rm::Sym(more, 8 * (i as i32 - 1))),
                _ => {
                    self.a.load(RCX, Rm::Sym(more, 8 * (i as i32 - 1)));
                    self.done(*d, RCX);
                }
            }
        }
    }

    /// Fixed places for a list of values, by type.
    fn places(&mut self, types: impl Iterator<Item = bool>, ints: &[u8; 7]) -> Vec<Loc> {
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

    fn preserve(&mut self, mut mask: u32, mut base: u32, restore: bool) {
        while mask != 0 {
            let r = mask.trailing_zeros() as u8;
            let l = if r < 16 { Loc::R(r) } else { Loc::X(r - 16) };
            let s = Loc::S(base);
            self.copy(&[if restore { (l, s) } else { (s, l) }]);
            mask &= mask - 1;
            base += 1;
        }
    }

    fn leave(&mut self) {
        for (i, l) in self.keep.clone().into_iter().enumerate() {
            let at = Rm::Mem(RSP, None, (32 + 8 * self.slots) as i32 + 16 * i as i32);
            match l {
                Loc::R(r) => self.a.load(r, at),
                Loc::X(x) => self.a.restore(x, at),
                _ => {}
            }
        }
        if self.frame != 0 {
            self.a
                .alu_imm(true, Alu::Add, Rm::Reg(RSP), self.frame as i32);
        }
        self.a.code.push(0xc3);
    }

    fn function(&mut self, index: usize) -> Option<()> {
        let f = &self.m.funcs[index];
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
        let uses = join(&mut ops, names.len(), local);
        let float: Vec<bool> = names
            .iter()
            .map(|r| self.m.regs[*r as usize].float())
            .collect();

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
        let packed = if index == self.m.entry as usize && f.params.is_empty() && !self.threaded {
            bit_array(&ops, self.m.storage)
        } else {
            None
        };
        let mut offsets = vec![0; n];
        for k in 1..n {
            if packed.is_none() && !heads[k] && matches!(ops[k], Op::Load { .. } | Op::Store { .. })
            {
                let (prior, rest) = ops.split_at_mut(k);
                offsets[k] = displacement(&prior[k - 1], &mut rest[0], |r| uses[local(r)] == 17)
                    .unwrap_or(0);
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
                Op::Host { .. } => calls.push((2 * k as u32 + 2, HOST_CHANGES)),
                _ => {}
            }
        }
        let params: Vec<bool> = f.params.iter().map(|r| float[local(*r)]).collect();
        let places = self.places(params.iter().copied(), &INT_ARGS);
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
                for (s, r) in args.iter().zip(INT_ARGS).skip(2).take(2) {
                    if let Src::R(x) = s {
                        wish[local(*x)].get_or_insert(Loc::R(r));
                    }
                }
            }
            let Op::Call { args, f, .. } = op else {
                continue;
            };
            let types: Vec<bool> = self.m.funcs[*f as usize]
                .params
                .iter()
                .map(|r| self.m.regs[*r as usize].float())
                .collect();
            let (mut i, mut x) = (0, 0);
            for (s, float) in args.iter().zip(types) {
                let k = if float { &mut x } else { &mut i };
                *k += 1;
                if let Src::R(r) = s {
                    let place = if float {
                        Loc::X(*k as u8 - 1)
                    } else {
                        Loc::R(*INT_ARGS.get(*k - 1).unwrap_or(&0))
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
                    h: Host::Sys(_),
                    args,
                    ..
                } => Some(args.len().saturating_sub(4)),
                Op::Host {
                    h: Host::Parse(_) | Host::Cut,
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
                Loc::R(r) => !float[i] && INTS.contains(r),
                Loc::X(x) => float[i] && *x > 2,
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
                    FLOATS.iter().map(|x| Loc::X(*x)).collect()
                } else {
                    INTS.iter().map(|r| Loc::R(*r)).collect()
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
                        FLOATS.into_iter().map(Loc::X).find(free)
                    } else {
                        INTS.into_iter().map(Loc::R).find(free)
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
        let mut changes_at = moves.into_iter().peekable();

        self.keep = (0..16)
            .map(Loc::R)
            .chain((0..16).map(Loc::X))
            .filter(|l| saved(*l) && used & bit(*l) != 0)
            .collect();
        let base = (outgoing + slots.len()) as u32;
        self.slots = (base + spill).next_multiple_of(2);
        let calling = ops
            .iter()
            .any(|o| matches!(o, Op::Call { .. } | Op::Host { .. } | Op::Exit { .. }));
        let bytes = 8 * self.slots + 16 * self.keep.len() as u32;
        // Calls need shadow space, and a stack aligned to 16 bytes.
        self.frame = if bytes == 0 && !calling {
            0
        } else {
            32 + bytes + 8
        };
        if self.frame > MAX_FRAME {
            return None;
        }
        let returned: Vec<bool> = f.returns.iter().map(|t| t.float()).collect();
        let rets = self.places(returned.into_iter(), &INT_RETS);
        let volatile = |m: u32| m & HOST_CHANGES;
        let mut changes = volatile(used);
        let mut below = 0;
        for l in places.iter().chain(&rets) {
            changes |= volatile(bit(*l));
        }
        for (_, m) in &calls {
            changes |= m;
        }
        for op in &ops {
            if let Op::Call { f, .. } = op {
                below = below.max(self.stack[*f as usize]);
            }
        }
        self.changes[index] = changes;
        self.stack[index] = below + self.frame + 8;
        self.locs = locs;

        // Prologue.
        self.a.align(16);
        self.starts[index] = self.a.code.len();
        if self.frame != 0 {
            // Touch each page in order, so that the guard page can grow.
            for page in 1..=self.frame / 4096 {
                self.a
                    .alu_imm(true, Alu::Or, Rm::Mem(RSP, None, -(4096 * page as i32)), 0);
            }
            self.a
                .alu_imm(true, Alu::Sub, Rm::Reg(RSP), self.frame as i32);
        }
        for (i, l) in self.keep.clone().into_iter().enumerate() {
            let at = Rm::Mem(RSP, None, (32 + 8 * self.slots) as i32 + 16 * i as i32);
            match l {
                Loc::R(r) => self.a.store(at, r),
                Loc::X(x) => self.a.save(at, x),
                _ => {}
            }
        }
        // A parameter that only unreachable code reads has no claim to its
        // place at the entry. Its copy could hit one that is needed.
        let moves: Vec<_> = f
            .params
            .iter()
            .zip(&places)
            .enumerate()
            .filter(|(i, _)| has(&live, *i))
            .map(|(_, (r, p))| (self.at(*r), *p))
            .collect();
        self.copy(&moves);

        let mut spots = vec![0; n + 1];
        let mut jumps: Vec<(usize, usize)> = Vec::new();

        let mut call_saves = saves.into_iter();
        let mut skip = 0;
        let mut flags = None;

        for k in 0..n {
            if k < skip {
                continue;
            }
            while changes_at.peek().is_some_and(|m| m.0 == k) {
                let (_, i, to, copy) = changes_at.next().unwrap();
                let from = std::mem::replace(&mut self.locs[i], to);
                if copy {
                    self.copy(&[(to, from)]);
                }
            }
            // A loop whose test repeats at its end starts after that test.
            let tested = |k: usize| loops[k] && matches!(ops[k], Op::Branch { .. });
            if loops[k] && !tested(k) || k > 0 && tested(k - 1) {
                self.a.align(16);
            }
            spots[k] = self.a.code.len();
            let previous = flags
                .take()
                .filter(|_| incoming[k] == 0 && !(k > 0 && tested(k - 1)));
            if dead[k] {
                continue;
            }

            let single = |r: Reg| uses[self.local[r as usize] as usize] == 17;
            if let Op::Load {
                ty: Ty::Bool,
                d,
                i,
                base,
            } = ops[k]
                && packed == Some(base)
            {
                let once = single(d);
                let mem = self.flag_word(base, i);
                self.a.load(RAX, mem);
                if !heads[k + 1]
                    && once
                    && let Loc::R(r) = self.src(i)
                    && let Some(end) = scan_flags(&ops, k, i, self.m.storage)
                {
                    self.a.unary(true, 2, Rm::Reg(RAX));
                    self.a.shift(true, Shift::Shr, RAX, None);
                    self.a.scan(0xbc, RAX, Rm::Reg(RAX));
                    let hit = self.a.branch(cc::NE);
                    self.a.alu_imm(true, Alu::Or, Rm::Reg(r), 63);
                    jumps.push((self.a.jump(), end));
                    self.a.here(hit);
                    self.a.alu(true, Alu::Add, r, Rm::Reg(RAX));
                    skip = k + 2;
                } else {
                    self.a.shift(true, Shift::Shr, RAX, None);
                    self.a.alu_imm(false, Alu::And, Rm::Reg(RAX), 1);
                    self.done(d, RAX);
                }
                continue;
            }
            if let Op::Store {
                ty: Ty::Bool,
                base,
                i,
                ..
            } = ops[k]
                && packed == Some(base)
            {
                let test = k
                    + 2
                    + usize::from(matches!(ops.get(k+2),Some(Op::Set{d,s:Src::R(r)}) if d==r));
                // Only the flags are observable after this straight loop.
                if incoming[k] == 1
                    && loops[k]
                    && test + 1 < n
                    && !heads[k + 1..=test].contains(&true)
                    && let Op::Bin {
                        op: Bin::Add,
                        ty: Ty::U(64),
                        d,
                        a,
                        b,
                    } = ops[k + 1]
                    && a == i
                    && i == Src::R(d)
                    && b != i
                    && let Op::Branch {
                        op: Bin::Lt,
                        ty: Ty::U(64),
                        a,
                        b: Src::K(limit),
                        when: true,
                        to,
                    } = ops[test]
                    && a == i
                    && to as usize == k
                    && limit == u64::from(self.m.storage)
                    && !has(
                        &live[block[test + 1] * words..],
                        self.local[d as usize] as usize,
                    )
                    && let (Loc::R(ptr), Loc::R(idx), Loc::R(step)) =
                        (self.src(base), self.src(i), self.src(b))
                {
                    let exits = self.mark_bits(ptr, idx, step, limit as i32);
                    let top = self.a.code.len();
                    self.set_bit(base, i);
                    self.a.alu(true, Alu::Add, idx, Rm::Reg(step));
                    self.a.alu_imm(true, Alu::Cmp, Rm::Reg(idx), limit as i32);
                    self.a.back(cc::B, top);
                    for at in exits {
                        self.a.here(at);
                    }
                    skip = test + 1;
                    continue;
                }
                self.set_bit(base, i);
                continue;
            }
            // An immediate rotate can take its input directly from the
            // preceding ALU operation. The two original shifts are dead.
            if k + 3 < n
                && rotate[k + 3]
                && !dead[k + 3]
                && dead[k + 1]
                && dead[k + 2]
                && !heads[k + 1..=k + 3].contains(&true)
                && let Op::Bin {
                    op: op @ (Bin::Xor | Bin::Add | Bin::Sub),
                    ty,
                    d,
                    a,
                    b,
                } = ops[k]
                && let Op::Bin {
                    a: Src::R(x),
                    d: out,
                    b: Src::K(n),
                    ..
                } = ops[k + 3]
                && d == x
                && uses[self.local[d as usize] as usize] == 18
                && let Loc::R(t) = self.at(out)
            {
                self.bin(op, ty, out, a, b);
                self.a.shift(ty.bits() == 64, Shift::Rol, t, Some(n as u8));
                skip = k + 4;
                continue;
            }
            // BSF already sets ZF exactly when ctz(x) reaches the width.
            if !heads[k + 1]
                && let Op::Un {
                    op: Un::Ctz,
                    ty: Ty::U(64) | Ty::I(64),
                    d,
                    a,
                } = ops[k]
                && let Op::Guard {
                    op: Bin::Lt,
                    ty: Ty::U(64),
                    a: Src::R(r),
                    b: Src::K(64),
                    trap,
                } = ops[k + 1]
                && r == d
            {
                let x = self.operand(a, RCX);
                if !heads[k + 2]
                    && !dead[k + 2]
                    && !rotate[k + 2]
                    && let Op::Bin {
                        op: Bin::Shr,
                        ty: Ty::U(64),
                        d: out,
                        a: v,
                        b: Src::R(by),
                    } = ops[k + 2]
                    && by == d
                    && v == a
                    && v != Src::R(d)
                {
                    // The variable shift consumes CL directly.
                    self.a.scan(0xbc, RCX, x);
                    self.traps.push((trap.into(), self.a.branch(cc::E) as u64));
                    self.done(d, RCX);
                    let t = self.out(out);
                    self.load(t, self.src(a));
                    self.a.shift(true, Shift::Shr, t, None);
                    self.done(out, t);
                    skip = k + 3;
                } else {
                    let out = self.out(d);
                    self.a.scan(0xbc, out, x);
                    self.traps.push((trap.into(), self.a.branch(cc::E) as u64));
                    self.done(d, out);
                    skip = k + 2;
                }
                continue;
            }
            if !heads[k + 1]
                && !dead[k + 1]
                && let Op::Load {
                    ty: Ty::U(8),
                    d,
                    base,
                    i,
                } = ops[k]
                && single(d)
            {
                match ops[k + 1] {
                    Op::Branch {
                        op,
                        ty: Ty::U(8),
                        a: Src::R(r),
                        b: Src::K(v @ 0..=255),
                        when,
                        to,
                    } if d == r => {
                        let mem = self.memory(Ty::U(8), base, i, offsets[k]);
                        self.a.cmp_byte(mem, v as u8);
                        let c = Self::condition(op, Ty::U(8)) ^ u8::from(!when);
                        jumps.push((self.a.branch(c), to as usize));
                        skip = k + 2;
                        continue;
                    }
                    Op::Bin {
                        op: Bin::Add,
                        ty: Ty::U(8),
                        d: out,
                        a,
                        b: Src::R(r),
                    } if r == d
                        && self.src(a) == self.at(out)
                        && matches!(self.at(out), Loc::R(_)) =>
                    {
                        let mem = self.memory(Ty::U(8), base, i, offsets[k]);
                        self.a.add_byte(self.out(out), mem);
                        skip = k + 2;
                        continue;
                    }
                    _ => {}
                }
            }
            if !heads[k + 1]
                && !dead[k + 1]
                && let Some((d, x, scale, off, wide)) = scaled(&ops[k..], single)
            {
                let t = self.out(d);
                let x = self.int(x, t);
                self.a.lea(wide, t, Rm::Mem(x, Some((x, scale)), off));
                self.done(d, t);
                skip = k + 2;
                continue;
            }
            if !heads[k + 1]
                && matches!(ops[k], Op::Bin { op: Bin::And, .. })
                && let Some(end) = self.select(&ops, k, &incoming, &uses, &dead)
            {
                skip = end;
                continue;
            }
            if !loops[k]
                && let Op::Branch { to, .. } = ops[k]
            {
                if incoming[k + 1] == 0
                    && let Some((x, lo, width, end, inside)) = range(&ops[k..], k)
                {
                    let r = self.int(x, RAX);
                    self.a.lea(true, RAX, Rm::Mem(r, None, -lo));
                    self.a.alu_imm(true, Alu::Cmp, Rm::Reg(RAX), width);
                    if inside {
                        if end > k || !self.a.short_branch(cc::BE, spots[end]) {
                            jumps.push((self.a.branch(cc::BE), end));
                        }
                        skip = k + 2;
                    } else if k > 0
                        && end == k + 3
                        && incoming[k] == 0
                        && incoming[k + 2] == 0
                        && let Op::Set { d, s: Src::K(1) } = ops[k + 2]
                        && !dead[k + 2]
                        && matches!(ops[k-1],Op::Set{d:r,s:Src::K(0)} if r==d)
                    {
                        self.a.setcc(cc::BE, RAX);
                        let t = self.out(d);
                        self.a.extend(t, Rm::Reg(RAX), 8, false);
                        self.done(d, t);
                        skip = end;
                    } else {
                        jumps.push((self.a.branch(cc::A), end));
                        skip = k + 2;
                    }
                    continue;
                }
                if to as usize == k + 2
                    && incoming[k + 1] == 0
                    && !dead[k + 1]
                    && let Op::Set { d, s: Src::R(src) } = ops[k + 1]
                    && let Loc::R(t) = self.at(d)
                    && let Op::Branch {
                        op, ty, a, b, when, ..
                    } = ops[k]
                    && !ty.float()
                {
                    let c = self.compare(op, ty, a, b);
                    self.a.cmov(c ^ u8::from(when), t, self.rm(self.at(src)));
                    skip = k + 2;
                    continue;
                }
                if to as usize == k + 2
                    && incoming[k + 1] == 0
                    && let Op::Jump { to: out } = ops[k + 1]
                    && out as usize > k
                    && let Op::Branch {
                        op, ty, a, b, when, ..
                    } = ops[k]
                {
                    for at in self.test(op, ty, a, b, !when) {
                        jumps.push((at, out as usize));
                    }
                    skip = k + 2;
                    continue;
                }
                let end = to as usize;
                if end >= k + 2
                    && end <= k + 3
                    && incoming[k + 1..end].iter().all(|i| *i == 0)
                    && (end == k + 2 || matches!(ops[k+2],Op::Set{d,s:Src::R(r)} if d==r))
                    && !dead[k + 1]
                    // A predicted branch can start a dependent load before
                    // the comparison finishes. Carry would serialize it.
                    && !indexed_after(&ops[k+1],&ops[end..])
                    && self.increment(&ops[k], &ops[k + 1])
                {
                    skip = end;
                    continue;
                }
                if let Some(end) = self.select(&ops, k, &incoming, &uses, &dead) {
                    skip = end;
                    continue;
                }
            }
            let save = if matches!(ops[k], Op::Call { .. } | Op::Host { .. }) {
                call_saves.next().unwrap()
            } else {
                0
            };
            self.preserve(save, base, false);
            match &ops[k] {
                Op::Set { d, s } => {
                    if *s == Src::R(*d) {
                        continue;
                    }
                    let (to, from) = (self.at(*d), self.src(*s));
                    match (to, from) {
                        (Loc::S(_), Loc::K(v)) if i32::try_from(v as i64).is_ok() => {
                            self.a.store_imm(8, self.rm(to), v as i32);
                        }
                        _ => self.copy(&[(to, from)]),
                    }
                }
                Op::Bin { ty, d, a, b, .. } if rotate[k] => {
                    let t = self.out(*d);
                    let count = match b {
                        Src::K(n) => Some(*n as u8),
                        _ => {
                            self.load(RCX, self.src(*b));
                            None
                        }
                    };
                    self.load(t, self.src(*a));
                    self.a.shift(ty.bits() == 64, Shift::Rol, t, count);
                    self.done(*d, t);
                }
                Op::Bin { op, ty, d, a, b } => self.bin(*op, *ty, *d, *a, *b),
                Op::Un { op, ty, d, a } => self.un(*op, *ty, *d, *a),
                Op::Cast { from, to, d, a } => self.cast(*from, *to, *d, *a),
                Op::Guard { op, ty, a, b, trap } => {
                    let key = (*op, *ty, *a, *b);
                    if let Some((old, c)) = previous
                        && old == key
                    {
                        self.traps
                            .push((u64::from(*trap), self.a.branch(c ^ 1) as u64));
                        flags = previous;
                        continue;
                    }
                    if !ty.float() {
                        let c = self.compare(*op, *ty, *a, *b);
                        flags = Some((key, c));
                        self.traps
                            .push((u64::from(*trap), self.a.branch(c ^ 1) as u64));
                        continue;
                    }
                    for at in self.test(*op, *ty, *a, *b, false) {
                        self.traps.push((u64::from(*trap), at as u64));
                    }
                }
                Op::Jump { to } => {
                    let to = *to as usize;
                    // Repeat the test of a loop at its end.
                    if let Some(Op::Branch {
                        op,
                        ty,
                        a,
                        b,
                        when,
                        to: out,
                    }) = ops.get(to)
                        && to <= k
                    {
                        for at in self.test(*op, *ty, *a, *b, !when) {
                            jumps.push((at, to + 1));
                        }
                        if *out as usize != k + 1 {
                            jumps.push((self.a.jump(), *out as usize));
                        }
                    } else if to != k + 1 {
                        jumps.push((self.a.jump(), to));
                    }
                }
                Op::Branch {
                    op,
                    ty,
                    a,
                    b,
                    when,
                    to,
                } => {
                    if !ty.float() {
                        let c = self.compare(*op, *ty, *a, *b);
                        flags = Some(((*op, *ty, *a, *b), c));
                        let c = c ^ u8::from(!*when);
                        let dest = *to as usize;
                        if dest > k || !self.a.short_branch(c, spots[dest]) {
                            jumps.push((self.a.branch(c), dest));
                        }
                        continue;
                    }
                    for at in self.test(*op, *ty, *a, *b, *when) {
                        jumps.push((at, *to as usize));
                    }
                }
                Op::Addr { d, at, data } => {
                    let t = self.out(*d);
                    self.a.lea(
                        true,
                        t,
                        Rm::Sym(if *data { DATA } else { STORAGE }, *at as i32),
                    );
                    self.done(*d, t);
                }
                Op::Load { ty, d, base, i } => {
                    flags =
                        previous.filter(|((_, _, a, b), _)| *a != Src::R(*d) && *b != Src::R(*d));
                    let from = self.memory(*ty, *base, *i, offsets[k]);
                    if let Ty::F(n) = ty {
                        let f = if *n == 64 { 0xf2 } else { 0xf3 };
                        let t = self.float_out(*d);
                        self.a.load_float(f, t, from);
                        self.float_done(f, *d, t);
                    } else {
                        let t = self.out(*d);
                        let bits = 8 * size(*ty) as u8;
                        self.a.extend(t, from, bits, matches!(ty, Ty::I(_)));
                        self.done(*d, t);
                    }
                }
                Op::Store { ty, base, i, v } => {
                    flags = previous;
                    let to = self.memory(*ty, *base, *i, offsets[k]);
                    let bytes = size(*ty) as u8;
                    let from = self.src(*v);
                    match (from, self.small(*v)) {
                        (Loc::X(x), _) => {
                            let f = if bytes == 8 { 0xf2 } else { 0xf3 };
                            self.a.store_float(f, to, x);
                        }
                        (Loc::K(k), _) if bytes < 8 => self.a.store_imm(bytes, to, k as i32),
                        (_, Some(k)) => self.a.store_imm(bytes, to, k),
                        _ => {
                            let r = self.int(*v, RAX);
                            self.a.store_low(bytes, to, r);
                        }
                    }
                }
                Op::Call { f, args, d } => {
                    let callee = &self.m.funcs[*f as usize];
                    let types: Vec<bool> = callee
                        .params
                        .iter()
                        .map(|r| self.m.regs[*r as usize].float())
                        .collect();
                    // Wide calls in workers use the caller's frame, not the shared area.
                    let threaded = self.threaded;
                    let outgoing = |l| match l {
                        Loc::A(i) if threaded => Loc::S(i),
                        _ => l,
                    };
                    let places = self.places(types.into_iter(), &INT_ARGS);
                    let moves: Vec<_> = places
                        .into_iter()
                        .map(outgoing)
                        .zip(args.iter().map(|s| self.src(*s)))
                        .collect();
                    self.copy(&moves);
                    let at = self.a.call();
                    self.calls.push((at, *f));
                    let types: Vec<bool> = callee.returns.iter().map(|t| t.float()).collect();
                    let places = self.places(types.into_iter(), &INT_RETS);
                    let moves: Vec<_> = d
                        .iter()
                        .map(|r| self.at(*r))
                        .zip(places.into_iter().map(outgoing))
                        .collect();
                    self.copy(&moves);
                }
                Op::Host {
                    h: Host::Zero,
                    args,
                    d,
                } if packed == args.first().copied() && packed.is_some() => {
                    let Src::K(n) = args[1] else { unreachable!() };
                    // The image already supplies zero bits on first entry.
                    if k != 1 || incoming[0] != 0 || incoming[1] != 0 {
                        self.host(Host::Zero, &[args[0], Src::K(n / 8)], d);
                    }
                }
                Op::Host {
                    h: Host::Count8,
                    args,
                    d,
                } if packed == args.first().copied() && packed.is_some() => {
                    self.count_flags(args, d[0]);
                }
                Op::Host { h, args, d } => self.host(*h, args, d),
                Op::Ret { v } => {
                    let moves: Vec<_> = rets
                        .iter()
                        .copied()
                        .zip(v.iter().map(|s| self.src(*s)))
                        .collect();
                    self.copy(&moves);
                    self.leave();
                }
                Op::Trap { trap } => {
                    let at = self.a.jump();
                    self.traps.push((u64::from(*trap), at as u64));
                }
                Op::Exit { v } => {
                    let v = self.src(*v);
                    self.load(RCX, v);
                    let f = self.symbol("host_exit");
                    self.a.call_symbol(f);
                }
            }
            self.preserve(save, base, true);
        }
        spots[n] = self.a.code.len();
        for (at, to) in jumps {
            self.a.point(at, spots[to]);
        }
        Some(())
    }
}

/// Options that the generated startup code carries.
pub struct Config {
    pub max_output: Option<u64>,
    /// Use the population count instruction.
    pub popcnt: bool,
    pub linux: bool,
}

fn generator(m: &Module, popcnt: bool) -> Gen<'_> {
    Gen {
        m,
        a: Asm::default(),
        starts: vec![usize::MAX; m.funcs.len()],
        changes: vec![HOST_CHANGES; m.funcs.len()],
        stack: vec![0; m.funcs.len()],
        calls: Vec::new(),
        traps: Vec::new(),
        consts: Vec::new(),
        seen: HashMap::default(),
        area: 0,
        threaded: m
            .funcs
            .iter()
            .flat_map(|f| &f.ops)
            .any(|op| callback(op).is_some()),
        symbols: Vec::new(),
        popcnt,
        local: vec![u32::MAX; m.regs.len()],
        locs: Vec::new(),
        frame: 0,
        keep: Vec::new(),
        slots: 0,
    }
}

/// None when the program needs more stack than a default thread offers, or
/// when the linker declines.
pub fn compile(m: &Module, config: &Config) -> Option<link::Image> {
    let mut g = generator(m, config.popcnt);
    // The entry point comes first and never returns.
    g.a.alu_imm(true, Alu::Sub, Rm::Reg(RSP), 40);
    let args = m.funcs.iter().flat_map(|f| &f.ops).any(|o| {
        matches!(
            o,
            Op::Host {
                h: Host::Arg | Host::ArgCount,
                ..
            }
        )
    });
    if m.funcs.iter().flat_map(|f| &f.ops).any(|op| {
        matches!(
            op,
            Op::Host {
                h: Host::Sys(Sys::Window | Sys::App),
                ..
            }
        )
    }) {
        let f = g.symbol("sys_dpi");
        g.a.call_symbol(f);
    }
    if args || config.max_output.is_some() {
        g.a.imm(RCX, config.max_output.unwrap_or(u64::MAX));
        g.a.imm(RDX, args.into());
        let f = g.symbol("host_start");
        g.a.call_symbol(f);
    }
    let at = g.a.call();
    g.calls.push((at, m.entry));
    g.a.load(RCX, Rm::Reg(RAX));
    let f = g.symbol("host_exit");
    g.a.call_symbol(f);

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
    for i in order {
        g.function(i)?;
    }
    if g.stack.iter().any(|&size| size > 700 << 10) {
        return None;
    }
    for (at, f) in std::mem::take(&mut g.calls) {
        g.a.point(at, g.starts[f as usize]);
    }

    // One short block per trap that code can reach.
    let mut texts = Vec::new();
    let mut traps = std::mem::take(&mut g.traps);
    arrange(&mut traps);
    let mut ends = Vec::new();
    let mut last = None;
    for (id, at) in traps {
        if last.is_none_or(|(seen, _)| seen != id) {
            last = Some((id, g.a.code.len()));
            let text = &m.traps[id as usize];
            g.a.lea(true, RCX, Rm::Sym(TEXTS, texts.len() as i32));
            g.a.imm(RDX, text.len() as u64 + 1);
            ends.push(g.a.jump());
            texts.extend_from_slice(text.as_bytes());
            texts.push(b'\n');
        }
        g.a.point(at as usize, last.unwrap().1);
    }
    for at in &ends {
        g.a.here(*at);
    }
    if !ends.is_empty() {
        g.a.alu_imm(true, Alu::And, Rm::Reg(RSP), -16);
        g.a.alu_imm(true, Alu::Sub, Rm::Reg(RSP), 32);
        let f = g.symbol("host_trap");
        g.a.call_symbol(f);
    }

    let mut object = Object::default();
    let mut code = Section::new(link::TEXT, g.a.code, 16);
    code.relocs = g.a.relocs;
    let zero = |size: u32| {
        let mut s = Section::new(link::BSS, Vec::new(), 16);
        s.size = size;
        s
    };
    let sections = [
        code,
        Section::new(link::RDATA, &m.data[..], 16),
        zero(m.storage),
        Section::new(link::RDATA, g.consts, 8),
        Section::new(link::RDATA, texts, 1),
        zero(8 * g.area),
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
    for name in g.symbols {
        object.symbols.push(Symbol {
            name,
            section: None,
            value: 0,
            public: true,
        });
    }
    object.symbols.push(Symbol {
        name: "start",
        section: Some(0),
        value: 0,
        public: true,
    });
    let (host, entry) = if config.linux {
        (&include_bytes!("linux.obj")[..], "linux_start")
    } else {
        (HOST, "start")
    };
    let needs = |prefix: &str| object.symbols.iter().any(|s| s.name.starts_with(prefix));
    let (system, windows) = (needs("sys_"), needs("win_"));
    let mut objects = vec![object, Object::parse(host)?];
    if system {
        objects.push(Object::parse(include_bytes!("system.obj"))?);
    }
    if windows {
        objects.push(Object::parse(include_bytes!("windows.obj"))?);
    }
    link::link(&objects, entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_strides_and_counts_cross_word_boundaries() {
        use Src::{K, R};
        let u = Ty::U(64);
        let ops = vec![
            Op::Addr {
                d: 0,
                at: 0,
                data: false,
            },
            Op::Set { d: 1, s: K(1) },
            Op::Host {
                h: Host::Zero,
                args: Box::new([R(0), K(8192)]),
                d: Box::new([]),
            },
            Op::Bin {
                op: Bin::Mul,
                ty: u,
                d: 2,
                a: R(1),
                b: R(1),
            },
            Op::Store {
                ty: Ty::Bool,
                base: R(0),
                i: R(2),
                v: K(1),
            },
            Op::Bin {
                op: Bin::Add,
                ty: u,
                d: 2,
                a: R(2),
                b: R(1),
            },
            Op::Branch {
                op: Bin::Lt,
                ty: u,
                a: R(2),
                b: K(8192),
                when: true,
                to: 4,
            },
            Op::Host {
                h: Host::Count8,
                args: Box::new([R(0), K(8192), K(1)]),
                d: Box::new([3]),
            },
            Op::Host {
                h: Host::PutU,
                args: Box::new([K(1), R(3), K(1)]),
                d: Box::new([]),
            },
            // Scan the clear bits independently, including full words.
            Op::Set { d: 2, s: K(0) },
            Op::Load {
                ty: Ty::Bool,
                d: 4,
                base: R(0),
                i: R(2),
            },
            Op::Branch {
                op: Bin::Ne,
                ty: Ty::Bool,
                a: R(4),
                b: K(0),
                when: true,
                to: 13,
            },
            Op::Bin {
                op: Bin::Add,
                ty: u,
                d: 3,
                a: R(3),
                b: K(1),
            },
            Op::Bin {
                op: Bin::Add,
                ty: u,
                d: 2,
                a: R(2),
                b: K(1),
            },
            Op::Branch {
                op: Bin::Lt,
                ty: u,
                a: R(2),
                b: K(8192),
                when: true,
                to: 10,
            },
            Op::Host {
                h: Host::PutU,
                args: Box::new([K(1), R(3), K(1)]),
                d: Box::new([]),
            },
            Op::Bin {
                op: Bin::Add,
                ty: u,
                d: 1,
                a: R(1),
                b: K(1),
            },
            Op::Branch {
                op: Bin::Lt,
                ty: u,
                a: R(1),
                b: K(91),
                when: true,
                to: 2,
            },
            Op::Ret {
                v: Box::new([K(0)]),
            },
        ];
        let f = Func {
            ops,
            returns: vec![u],
            ..Func::default()
        };
        let m = Module {
            funcs: vec![f],
            storage: 8192,
            regs: vec![u, u, u, u, Ty::Bool],
            ..Module::default()
        };
        let config = Config {
            popcnt: false,
            linux: false,
            max_output: None,
        };
        let file = compile(&m, &config).unwrap().file(false);
        let dir = tempfile::tempdir_in("target").unwrap();
        let exe = dir.path().join("strides.exe");
        std::fs::write(&exe, file).unwrap();
        let run = std::process::Command::new(exe).output().unwrap();
        assert!(run.status.success());
        let want: String = (1..91)
            .map(|s: usize| format!("{}\n8192\n", (8192 - s * s).div_ceil(s)))
            .collect();
        assert_eq!(run.stdout, want.as_bytes());
    }

    #[test]
    fn only_pack_unobserved_flag_storage() {
        let mut ops = vec![
            Op::Addr {
                d: 0,
                at: 0,
                data: false,
            },
            Op::Store {
                ty: Ty::Bool,
                base: Src::R(0),
                i: Src::K(63),
                v: Src::K(1),
            },
        ];
        assert_eq!(bit_array(&ops, 4096), Some(Src::R(0)));
        assert_eq!(bit_array(&ops, 4097), None);
        ops.push(Op::Set { d: 1, s: Src::R(0) });
        assert_eq!(bit_array(&ops, 4096), None);
        ops.pop();
        ops.push(Op::Host {
            h: Host::Write,
            args: Box::new([Src::K(1), Src::R(0), Src::K(4096)]),
            d: Box::new([]),
        });
        assert_eq!(bit_array(&ops, 4096), None);
    }
    #[test]
    fn join_renames_the_back_edge_only_before_a_label() {
        let next = Op::Bin {
            op: Bin::Add,
            ty: Ty::U(64),
            d: 1,
            a: Src::R(0),
            b: Src::K(1),
        };
        let test = Op::Branch {
            op: Bin::Lt,
            ty: Ty::U(64),
            a: Src::R(1),
            b: Src::K(9),
            when: true,
            to: 0,
        };
        let mut ops = [next, Op::Set { d: 0, s: Src::R(1) }, test.clone(), test];
        ops[2] = Op::Branch {
            op: Bin::Eq,
            ty: Ty::U(64),
            a: Src::R(1),
            b: Src::K(7),
            when: true,
            to: 3,
        };
        join(&mut ops, 2, |r| r as usize);
        assert!(matches!(ops[2], Op::Branch { a: Src::R(0), .. }));
        assert!(matches!(ops[3], Op::Branch { a: Src::R(1), .. }));
    }
    #[test]
    fn conditional_index_can_feed_a_checked_load() {
        let inc = Op::Bin {
            op: Bin::Add,
            ty: Ty::U(64),
            d: 1,
            a: Src::R(1),
            b: Src::K(1),
        };
        let check = Op::Guard {
            op: Bin::Lt,
            ty: Ty::U(64),
            a: Src::R(1),
            b: Src::K(4),
            trap: 0,
        };
        let load = |i| Op::Load {
            ty: Ty::U(64),
            d: 2,
            base: Src::R(0),
            i: Src::R(i),
        };
        assert!(indexed_after(&inc, &[check, load(1)]));
        assert!(!indexed_after(&inc, &[load(3)]));
    }
    #[test]
    fn index_displacement_is_in_bytes() {
        let add = Op::Bin {
            op: Bin::Add,
            ty: Ty::U(64),
            d: 1,
            a: Src::R(0),
            b: Src::K(u64::MAX),
        };
        let mut load = Op::Load {
            ty: Ty::U(32),
            d: 2,
            base: Src::R(3),
            i: Src::R(1),
        };
        assert_eq!(displacement(&add, &mut load, |_| false), None);
        assert_eq!(displacement(&add, &mut load, |_| true), Some(-4));
        assert!(matches!(load, Op::Load { i: Src::R(0), .. }));
    }

    #[test]
    fn spill_moves_outside_the_back_edge() {
        let mut f = Func {
            params: (0..13).collect(),
            returns: vec![Ty::U(64)],
            ..Func::default()
        };
        let inc = |d| Op::Bin {
            op: Bin::Add,
            ty: Ty::U(64),
            d,
            a: Src::R(d),
            b: Src::K(1),
        };
        let repeat = |r, to| Op::Branch {
            op: Bin::Lt,
            ty: Ty::U(64),
            a: Src::R(r),
            b: Src::K(9),
            when: true,
            to,
        };
        // Twelve counters fill the pool before the smaller second loop.
        for _ in 0..2 {
            f.ops.extend((1..13).map(inc));
        }
        for r in 1..13 {
            f.ops.push(Op::Guard {
                op: Bin::Lt,
                ty: Ty::U(64),
                a: Src::R(r),
                b: Src::K(100),
                trap: 0,
            });
        }
        f.ops.push(repeat(1, 0));
        f.ops.extend([
            inc(0),
            repeat(0, 37),
            Op::Ret {
                v: Box::new([Src::R(0)]),
            },
        ]);
        let m = Module {
            funcs: vec![f],
            regs: vec![Ty::U(64); 13],
            ..Module::default()
        };
        let mut g = generator(&m, false);
        g.function(0).unwrap();
        assert!(matches!(g.at(0), Loc::S(_)));
        // add qword [rsp + disp8], 1 must not occur in the loop.
        assert!(
            !g.a.code
                .windows(6)
                .any(|w| matches!(w, [0x48, 0x83, 0x44, 0x24, _, 1]))
        );
    }

    #[test]
    fn hot_values_survive_a_cold_call_in_registers() {
        let mut f = Func::default();
        for d in 0..9 {
            f.ops.push(Op::Set { d, s: Src::K(1) });
        }
        f.ops.push(Op::Host {
            h: Host::Flush,
            args: Box::new([]),
            d: Box::new([]),
        });
        for d in 0..9 {
            f.ops.push(Op::Bin {
                op: Bin::Add,
                ty: Ty::U(64),
                d,
                a: Src::R(d),
                b: Src::K(1),
            });
        }
        f.ops.push(Op::Branch {
            op: Bin::Lt,
            ty: Ty::U(64),
            a: Src::R(0),
            b: Src::K(5),
            when: true,
            to: 10,
        });
        f.ops.push(Op::Ret {
            v: (0..9).map(Src::R).collect(),
        });
        f.returns = vec![Ty::U(64); 9];
        let m = Module {
            funcs: vec![f],
            regs: vec![Ty::U(64); 9],
            ..Module::default()
        };
        let mut g = generator(&m, false);
        g.function(0).unwrap();
        assert!(g.locs.iter().all(|l| matches!(l, Loc::R(_))));
        assert_eq!(g.slots, 2);
    }
    #[test]
    fn rotate_keeps_the_count_and_width() {
        let bin = |op, d, a, b| Op::Bin {
            op,
            ty: Ty::U(32),
            d,
            a,
            b,
        };
        let mut ops = [
            bin(Bin::Shl, 1, Src::R(0), Src::K(7)),
            bin(Bin::Shr, 2, Src::R(0), Src::K(25)),
            bin(Bin::Or, 3, Src::R(1), Src::R(2)),
        ];
        assert!(matches!(
            rotation(&ops, |_| true),
            Some(Op::Bin {
                d: 3,
                b: Src::K(7),
                ..
            })
        ));
        ops[1] = bin(Bin::Shr, 2, Src::R(0), Src::K(24));
        assert!(rotation(&ops, |_| true).is_none());
    }
    #[test]
    fn scale_needs_a_private_intermediate() {
        let ops = [
            Op::Bin {
                op: Bin::Mul,
                ty: Ty::U(64),
                d: 1,
                a: Src::K(3),
                b: Src::R(0),
            },
            Op::Bin {
                op: Bin::Add,
                ty: Ty::U(64),
                d: 2,
                a: Src::R(1),
                b: Src::K(7),
            },
        ];
        assert_eq!(scaled(&ops, |r| r == 1), Some((2, Src::R(0), 1, 7, true)));
        assert_eq!(scaled(&ops, |_| false), None);
    }
}
