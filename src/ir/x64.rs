//! Turn a register program into x64 machine code without an external compiler.
use super::asm::*;
use super::build::system::Sys;
use super::*;
use crate::link::{self, Object};
static HOST: &[u8] = include_bytes!("host.obj");

const INT_ARGS: [u8; 7] = [RCX, RDX, 8, 9, 10, 11, RAX];
const INT_RETS: [u8; 7] = [RAX, RDX, RCX, 8, 9, 10, 11];
/// Registers that hold values, those that calls may change first. rax, rcx,
/// rdx and xmm0 to xmm2 stay free for single instructions.
const INTS: [u8; 12] = [8, 9, 10, 11, 6, 7, 3, 5, 12, 13, 14, 15];
const FLOATS: [u8; 13] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const HOST_CHANGES: u32 = 0x0f00 | 0x3f << 16;

use super::native::*;
type Gen<'a> = Generator<'a, Asm>;
static MACHINE: Machine = Machine {
    ints: &INTS,
    floats: &FLOATS,
    args: INT_ARGS,
    rets: INT_RETS,
    changes: HOST_CHANGES,
    x64: true,
};
impl Copies for Gen<'_> {
    fn transfer(&mut self, d: Loc, s: Loc) {
        match d {
            Loc::R(r) => self.load(r, s),
            Loc::X(x) => self.load_float(0xf2, x, s),
            _ => match s {
                Loc::R(r) => self.a.store(self.rm(d), r),
                Loc::X(x) => self.a.store_float(0xf2, self.rm(d), x),
                _ => {
                    self.load(RAX, s);
                    self.a.store(self.rm(d), RAX);
                }
            },
        }
    }
    fn swap(&mut self, d: Loc, s: Loc) {
        match (d, s) {
            (Loc::R(d), Loc::R(s)) => self.a.swap(d, s),
            (Loc::X(d), Loc::X(s)) => {
                for (x, y) in [(d, s), (s, d), (d, s)] {
                    self.a.bits(0x57, x, y);
                }
            }
            _ => unreachable!(),
        }
    }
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

/// Fuse `x + k + y` into one `lea`.
fn sum_lea(ops: &[Op], single: impl Fn(Reg) -> bool) -> Option<(Reg, Src, Src, i32, bool)> {
    let [first, second, ..] = ops else {
        return None;
    };
    let (
        Op::Bin {
            op: Bin::Add,
            ty,
            d: tmp,
            a,
            b,
        },
        Op::Bin {
            op: Bin::Add,
            ty: out,
            d,
            a: p,
            b: q,
        },
    ) = (first, second)
    else {
        return None;
    };
    if ty != out || !matches!(ty, Ty::U(32 | 64) | Ty::I(64)) || !single(*tmp) {
        return None;
    }
    let (x, k) = match (a, b) {
        (x @ Src::R(_), Src::K(k)) | (Src::K(k), x @ Src::R(_)) => (*x, *k),
        _ => return None,
    };
    let y = match (p, q) {
        (Src::R(r), y @ Src::R(s)) | (y @ Src::R(s), Src::R(r)) if r == tmp && s != tmp => *y,
        _ => return None,
    };
    let k = i32::try_from(k as i64).ok()?;
    Some((*d, x, y, k, ty.bits() == 64))
}

/// Fuse `x * (2 | 6 | 10 | 18) + y` into 1 or 2 `lea` instructions.
fn mul_add_lea(ops: &[Op], single: impl Fn(Reg) -> bool) -> Option<(Reg, Src, Src, u64, bool)> {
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
            a: p,
            b: q,
        },
        ..,
    ] = ops
    else {
        return None;
    };
    if ty != out || !matches!(ty, Ty::U(32 | 64) | Ty::I(64)) || !single(*tmp) {
        return None;
    }
    let (x, factor) = match (a, b) {
        (x, Src::K(k)) | (Src::K(k), x) => (*x, *k),
        _ => return None,
    };
    if !matches!(factor, 2 | 6 | 10 | 18) {
        return None;
    }
    let y = match (p, q) {
        (Src::R(r), y) | (y, Src::R(r)) if r == tmp && *y != Src::R(*tmp) => *y,
        _ => return None,
    };
    Some((*d, x, y, factor, ty.bits() == 64))
}

// True when an Op::Host can be emitted inline without a call or register saves.
fn inline_host_kind(op: &Op, const_data: &[Option<usize>], data_len: usize) -> bool {
    let Op::Host { h, args, d } = op else {
        return false;
    };
    match h {
        Host::Copy => matches!(args.as_ref(), [_, Src::K(0..=16), _]) && d.is_empty(),
        Host::Equal => {
            let [pa, na, pb, nb] = args.as_ref() else {
                return false;
            };
            d.len() == 1
                && (literal_data(*pa, *na, const_data, data_len).is_some()
                    || literal_data(*pb, *nb, const_data, data_len).is_some())
        }
        _ => false,
    }
}

fn literal_data(
    ptr: Src,
    len: Src,
    const_data: &[Option<usize>],
    data_len: usize,
) -> Option<(usize, usize)> {
    let (Src::R(r), Src::K(n @ 1..=16)) = (ptr, len) else {
        return None;
    };
    let at = const_data.get(r as usize).copied().flatten()?;
    (at.checked_add(n as usize)? <= data_len).then_some((at, n as usize))
}

// Compute registers defined exactly once as Op::Addr { data: true }.
fn const_data_regs(params: &[Reg], ops: &[Op], reg_count: usize) -> Vec<Option<usize>> {
    let mut defs = vec![0u32; reg_count];
    let mut addr = vec![None; reg_count];
    for &p in params {
        defs[p as usize] += 1;
    }
    for op in ops {
        if let Op::Addr { d, at, data: true } = *op {
            addr[d as usize] = Some(at as usize);
        }
        writes(op, |r| defs[r as usize] += 1);
    }
    for (i, slot) in addr.iter_mut().enumerate() {
        if defs[i] != 1 {
            *slot = None;
        }
    }
    addr
}

// True when every predecessor of a hardware Div ends with a matching Rem (optionally
// followed by a zero test on the remainder) so RAX already holds the exact quotient.
fn div_from_rax_table(ops: &[Op], dead: &[bool], moves_at: &[bool]) -> Vec<bool> {
    let n = ops.len();
    let mut incoming = vec![0u32; n];
    let mut preds = vec![Vec::<usize>::new(); n];
    for (j, op) in ops.iter().enumerate() {
        if let Op::Branch { to, .. } | Op::Jump { to } = op {
            let t = *to as usize;
            if t < n {
                incoming[t] += 1;
                preds[t].push(j);
            }
        }
        if j + 1 < n
            && !matches!(
                op,
                Op::Jump { .. } | Op::Trap { .. } | Op::Exit { .. } | Op::Ret { .. }
            )
        {
            preds[j + 1].push(j);
        }
    }
    let mut out = vec![false; n];
    for (k, op) in ops.iter().enumerate() {
        let Op::Bin {
            op: Bin::Div,
            ty: ty @ (Ty::U(64) | Ty::I(64)),
            a: a @ Src::R(_),
            b: b @ Src::R(_),
            ..
        } = *op
        else {
            continue;
        };
        if moves_at[k] || preds[k].is_empty() || dead[k] {
            continue;
        }
        let ok = preds[k].iter().all(|&p| {
            if dead[p] || moves_at[p] {
                return false;
            }
            match ops[p] {
                Op::Bin {
                    op: Bin::Rem,
                    ty: rty,
                    d: rem,
                    a: ra,
                    b: rb,
                } => rty == ty && ra == a && rb == b && Src::R(rem) != a && Src::R(rem) != b,
                Op::Branch {
                    op: Bin::Eq | Bin::Ne,
                    ty: bty,
                    a: Src::R(rem),
                    b: Src::K(0),
                    ..
                } if p > 0 && bty == ty && incoming[p] == 0 && !dead[p - 1] && !moves_at[p - 1] => {
                    matches!(
                        ops[p - 1],
                        Op::Bin {
                            op: Bin::Rem,
                            ty: rty,
                            d: rd,
                            a: ra,
                            b: rb,
                        } if rd == rem
                            && rty == ty
                            && ra == a
                            && rb == b
                            && Src::R(rem) != a
                            && Src::R(rem) != b
                    )
                }
                _ => false,
            }
        });
        out[k] = ok;
    }
    out
}

// When `if cmp(a, b) { idx = other }` immediately precedes `dst = load(base, idx)`
// and `a`/`b` are already loaded from `(base, other)` and `(base, idx)`, select
// both the index and value with cmov to avoid the mispredicted branch and reload.
struct SelectLoad {
    v_other: Reg,
    v_idx: Reg,
    idx: Reg,
    other: Reg,
    dst: Reg,
    skip_to: usize,
    recheck_guard: Option<(Src, u64)>,
}

fn select_index_and_load(
    ops: &[Op],
    k: usize,
    incoming: &[u8],
    dead: &[bool],
    moves_at: &[bool],
) -> Option<SelectLoad> {
    let Op::Branch {
        ty,
        a: Src::R(ba),
        b: Src::R(bb),
        to,
        ..
    } = ops[k]
    else {
        return None;
    };
    if ty.float()
        || to as usize != k + 2
        || k + 2 >= ops.len()
        || incoming[k + 1] != 0
        || dead[k + 1]
        || moves_at[k + 1]
        || moves_at[k + 2]
    {
        return None;
    }
    let Op::Set {
        d: idx,
        s: Src::R(other),
    } = ops[k + 1]
    else {
        return None;
    };
    if idx == other {
        return None;
    }
    let (load_pc, guard_info) = match &ops[k + 2] {
        Op::Load { .. } => (k + 2, None),
        Op::Guard {
            op: Bin::Lt,
            ty: Ty::U(64),
            a: Src::R(ga),
            b,
            trap,
        } if *ga == idx && k + 3 < ops.len() && incoming[k + 3] == 0 && !moves_at[k + 3] => {
            (k + 3, Some((*b, u64::from(*trap))))
        }
        _ => return None,
    };
    let guard_lim = guard_info.map(|(b, _)| b);
    let Op::Load {
        ty: lty,
        d: dst,
        base,
        i: Src::R(li),
    } = ops[load_pc]
    else {
        return None;
    };
    if li != idx || lty != ty {
        return None;
    }
    let mut other_load = None::<(usize, Reg)>;
    let mut idx_load = None::<(usize, Reg)>;
    let mut guarded_other = false;
    let mut guarded_idx = false;
    for p in (k.saturating_sub(8)..k).rev() {
        match ops[p] {
            Op::Load {
                ty: t,
                d,
                base: b,
                i: Src::R(ri),
            } if t == lty && b == base => {
                if ri == other && other_load.is_none() {
                    other_load = Some((p, d));
                } else if ri == idx && idx_load.is_none() {
                    idx_load = Some((p, d));
                }
            }
            Op::Guard {
                op: Bin::Lt,
                ty: Ty::U(64),
                a: Src::R(ga),
                b,
                ..
            } if Some(b) == guard_lim => {
                if ga == other && other_load.is_some() {
                    guarded_other = true;
                }
                if ga == idx && idx_load.is_some() {
                    guarded_idx = true;
                }
            }
            Op::Branch {
                op: Bin::Lt,
                ty: Ty::U(64),
                a: Src::R(ga),
                b,
                when: false,
                ..
            } if Some(b) == guard_lim => {
                if ga == other && other_load.is_some() {
                    guarded_other = true;
                }
                if ga == idx && idx_load.is_some() {
                    guarded_idx = true;
                }
            }
            Op::Store { .. } | Op::Call { .. } | Op::Host { .. } | Op::Jump { .. } => break,
            Op::Branch { .. } => break,
            _ => {}
        }
        if incoming[p] != 0 {
            break;
        }
    }
    let (Some((p_other, v_other)), Some((p_idx, v_idx))) = (other_load, idx_load) else {
        return None;
    };
    if v_other == v_idx || !((ba == v_other && bb == v_idx) || (ba == v_idx && bb == v_other)) {
        return None;
    }
    let recheck_guard = guard_info.filter(|_| !guarded_other || !guarded_idx);
    let start = p_other.min(p_idx);
    for op in &ops[start + 1..k] {
        let mut ok = true;
        writes(op, |w| {
            ok &= w != idx
                && w != other
                && Src::R(w) != base
                && Some(Src::R(w)) != guard_lim
                && (w != v_other || op_is_load_at(ops, p_other, v_other))
                && (w != v_idx || op_is_load_at(ops, p_idx, v_idx));
        });
        if !ok {
            return None;
        }
    }
    // Check v_other and v_idx are not clobbered strictly after their own loads.
    for op in &ops[p_other + 1..k] {
        let mut ok = true;
        writes(op, |w| ok &= w != v_other);
        if !ok {
            return None;
        }
    }
    for op in &ops[p_idx + 1..k] {
        let mut ok = true;
        writes(op, |w| ok &= w != v_idx);
        if !ok {
            return None;
        }
    }
    Some(SelectLoad {
        v_other,
        v_idx,
        idx,
        other,
        dst,
        skip_to: load_pc + 1,
        recheck_guard,
    })
}

fn op_is_load_at(ops: &[Op], at: usize, d: Reg) -> bool {
    matches!(ops[at], Op::Load { d: ld, .. } if ld == d)
}

/// A reference count or field update with no live intermediate value.
/// A following last-owner test can use the zero flag from the subtraction.
fn word_step(ops: &[Op], uses: impl Fn(Reg) -> u8) -> Option<(Src, Src, Alu, Option<u32>)> {
    let [
        Op::Load {
            ty: U64,
            d,
            base,
            i: i @ Src::K(_),
        },
        Op::Bin {
            op: op @ (Bin::Add | Bin::Sub),
            ty: U64,
            d: out,
            a: Src::R(x),
            b: Src::K(1),
        },
        Op::Store {
            ty: U64,
            base: to,
            i: j,
            v: Src::R(y),
        },
        rest @ ..,
    ] = ops
    else {
        return None;
    };
    if base != to || i != j || x != d || y != out || uses(*d) != 17 {
        return None;
    }
    let target = match (uses(*out), rest.first()) {
        (17, _) => None,
        (
            18,
            Some(Op::Branch {
                op: Bin::Ne,
                ty: U64,
                a: Src::R(r),
                b: Src::K(0),
                when: true,
                to,
            }),
        ) if r == out => Some(*to),
        _ => return None,
    };
    let alu = if *op == Bin::Add { Alu::Add } else { Alu::Sub };
    Some((*base, *i, alu, target))
}

// A predicted branch can start a dependent load before the comparison
// finishes. Both a conditional move and a carry would serialize it.
fn indexed_after(update: &Op, ops: &[Op]) -> bool {
    let (Op::Bin { d, .. } | Op::Set { d, .. }) = update else {
        return false;
    };
    let op = match ops {
        [Op::Guard { .. }, op, ..] | [op, ..] => op,
        _ => return false,
    };
    matches!(op,Op::Load{i:Src::R(r),..} if r==d)
}

// Consecutive equality branches with one destination form a set test.
fn membership(ops: &[Op], incoming: &[u8]) -> Option<(Src, u64, usize)> {
    let Op::Branch { a, to, .. } = ops[0] else {
        return None;
    };
    let mut mask = 0u64;
    let mut n = 0;
    for op in ops {
        if n > 0 && incoming[n] != 0 {
            break;
        }
        match *op {
            Op::Branch {
                op: Bin::Eq,
                ty: Ty::U(_),
                a: x,
                b: Src::K(i @ 0..=63),
                when: true,
                to: t,
            } if x == a && t == to => mask |= 1 << i,
            _ => break,
        }
        n += 1;
    }
    (n >= 3 && n < ops.len()).then_some((a, mask, n))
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
    Add(Src, i32, Ty),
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
            [
                Op::Bin {
                    op: Bin::Add | Bin::Sub,
                    ty,
                    d,
                    a,
                    b,
                },
            ] if !ty.float() => {
                let (x, k) = match (op_is_add(&ops[0]), a, b) {
                    (true, x, Src::K(k)) | (true, Src::K(k), x) => (*x, *k as i64),
                    (false, x, Src::K(k)) => (*x, (*k as i64).checked_neg()?),
                    _ => return None,
                };
                Some((*d, Self::Add(x, i32::try_from(k).ok()?, *ty)))
            }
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
fn op_is_add(op: &Op) -> bool {
    matches!(op, Op::Bin { op: Bin::Add, .. })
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

    fn arm(&mut self, arm: Arm, t: u8, truncate: bool) {
        match arm {
            Arm::Copy(x) => self.load(t, self.src(x)),
            Arm::Lea(x, scale, off) => {
                let x = self.int(x, t);
                self.a.lea(true, t, Rm::Mem(x, Some((x, scale)), off));
            }
            Arm::Add(x, off, ty) => {
                let (bits, signed) = (ty.bits(), matches!(ty, Ty::I(_)));
                let x = self.int(x, t);
                self.a.lea(bits == 64, t, Rm::Mem(x, None, off));
                if truncate && (bits < 32 || (signed && bits < 64)) {
                    self.a.extend(t, Rm::Reg(t), bits, signed);
                }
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
        let single = |r: Reg| uses[self.regs.local[r as usize] as usize] == 17;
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
            && uses[self.regs.local[d as usize] as usize] == 33
            && incoming[end] == 1
            && !dead[end]
        {
            (*out, end + 1)
        } else {
            (d, end)
        };
        let byte_store = self.m.regs[d as usize] == Ty::U(8)
            && matches!(
                ops.get(end),
                Some(Op::Store {
                    ty: Ty::U(8),
                    base,
                    i,
                    v: Src::R(r),
                }) if *r == d && *base != Src::R(d) && *i != Src::R(d)
            )
            && incoming[end] == 0
            && matches!(uses[self.regs.local[d as usize] as usize], 17 | 33);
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
            self.arm(right, RDX, !byte_store);
            out = self.out(d);
            self.arm(left, out, !byte_store);
            if op == Bin::Eq { cc::AE } else { cc::B }
        } else {
            self.arm(left, RAX, !byte_store);
            self.arm(right, RDX, !byte_store);
            self.compare(op, ty, a, b)
        };
        self.a.cmov(c ^ u8::from(!when), out, Rm::Reg(RDX));
        self.done(d, out);
        Some(end)
    }

    #[inline(never)]
    fn rm(&self, l: Loc) -> Rm {
        match l {
            Loc::R(r) | Loc::X(r) => Rm::Reg(r),
            Loc::S(s) => Rm::Mem(RSP, None, (32 + 8 * s) as i32),
            Loc::A(a) if self.regs.threaded => {
                Rm::Mem(RSP, None, (self.regs.frame + 40 + 8 * a) as i32)
            }
            Loc::A(a) => Rm::Sym(AREA, 8 * a as i32),
            Loc::K(_) | Loc::Gone => unreachable!(),
        }
    }

    // Integer operands.
    #[inline(never)]
    fn load(&mut self, d: u8, l: Loc) {
        match l {
            Loc::K(k) => self.a.imm(d, k),
            Loc::X(x) => self.a.float_bits(true, d, x),
            Loc::Gone => {}
            _ => self.a.load(d, self.rm(l)),
        }
    }
    /// The register that holds a value, or `tmp` after loading it there.
    #[inline(never)]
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
    #[inline(never)]
    fn out(&self, d: Reg) -> u8 {
        if let Loc::R(r) = self.at(d) { r } else { RAX }
    }
    #[inline(never)]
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
    #[inline(never)]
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
    #[inline(never)]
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
    #[inline(never)]
    fn float_done(&mut self, f: u8, d: Reg, from: u8) {
        match self.at(d) {
            Loc::X(x) => self.a.load_float(f, x, Rm::Reg(from)),
            Loc::S(_) => self.a.store_float(f, self.rm(self.at(d)), from),
            _ => {}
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
        if matches!(op, Bin::Adds | Bin::Subs | Bin::Muls) {
            self.load(RAX, self.src(a));
            self.sum(op, RAX, b);
            return cc::NO;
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
    /// Arithmetic that leaves the overflow flag.
    fn sum(&mut self, op: Bin, t: u8, b: Src) {
        let alu = match op {
            Bin::Adds => Alu::Add,
            Bin::Subs => Alu::Sub,
            _ => {
                return if let Some(k) = self.small(b) {
                    self.a.imul_imm(true, t, Rm::Reg(t), k);
                } else {
                    let y = self.operand(b, RCX);
                    self.a.imul(true, t, y);
                };
            }
        };
        if let Some(k) = self.small(b) {
            self.a.alu_imm(true, alu, Rm::Reg(t), k);
        } else {
            let y = self.operand(b, RCX);
            self.a.alu(true, alu, t, y);
        }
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
            (Bin::Mul, Loc::R(x), Loc::K(k @ (6 | 10 | 18)), _) => {
                self.a.lea(
                    whole,
                    t,
                    Rm::Mem(x, Some((x, (k / 2 - 1).trailing_zeros() as u8)), 0),
                );
                self.a.alu(whole, Alu::Add, t, Rm::Reg(t));
            }
            (Bin::Mul, Loc::R(x), Loc::K(k), _)
                if (whole || (!signed && bits == 32))
                    && x != t
                    && shift_add_sub(k, whole).is_some() =>
            {
                let (sh, sub) = shift_add_sub(k, whole).unwrap();
                self.a.load(t, Rm::Reg(x));
                self.a.shift(whole, Shift::Shl, t, Some(sh));
                self.a
                    .alu(whole, if sub { Alu::Sub } else { Alu::Add }, t, Rm::Reg(x));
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

    #[inline(never)]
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
            } else if let Some((k, m, s)) = even_div_magic(by) {
                self.a.load(RDX, x);
                self.a.imm(RAX, m);
                self.a.shift(true, Shift::Shr, RDX, Some(k));
                self.a.unary(true, 4, Rm::Reg(RDX));
                self.a.shift(true, Shift::Shr, RDX, Some(s));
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

    #[inline(never)]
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

    #[inline(never)]
    fn un(&mut self, op: Un, ty: Ty, d: Reg, a: Src) {
        let (bits, signed) = (ty.bits(), matches!(ty, Ty::I(_)));
        if matches!(op, Un::Bits | Un::Natural) {
            let l = self.src(a);
            if ty.float() {
                let t = self.float_out(d);
                self.load_float(0xf2, t, l);
                return self.float_done(0xf2, d, t);
            }
            let t = self.out(d);
            self.load(t, l);
            return self.done(d, t);
        }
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

    #[inline(never)]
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

impl Gen<'_> {
    /// Call a library with the Windows convention. The place of an argument
    /// decides its register, and its type the kind of register.
    fn native(&mut self, k: u32, args: &[Src], d: &[Reg]) {
        let m = self.m;
        let f = &m.natives[k as usize];
        let moves: Vec<_> = (args.iter().enumerate())
            .map(|(i, s)| {
                let to = match i {
                    0..4 if f.floats >> i & 1 != 0 => Loc::X(i as u8),
                    0..4 => Loc::R(INT_ARGS[i]),
                    _ => Loc::S(i as u32 - 4),
                };
                (to, self.src(*s))
            })
            .collect();
        self.copy(&moves);
        if f.at.is_none() && f.parts().0 == "linux" {
            let symbol = self.symbol(f.parts().1);
            self.a.call_symbol(symbol);
        } else {
            let symbol = self.symbol(&f.symbol);
            self.a.call_import(symbol);
        }
        if let [d] = d {
            match self.at(*d) {
                Loc::Gone => {}
                to if f.float => self.copy(&[(to, Loc::X(0))]),
                _ => self.done(*d, RAX),
            }
        }
    }

    fn inline_copy(&mut self, src: Src, n: u64, dst: Src) {
        if n == 0 {
            return;
        }
        let s = self.int(src, RAX);
        match n {
            1 | 2 | 4 => {
                self.a.extend(RCX, Rm::Mem(s, None, 0), 8 * n as u8, false);
                let d = self.int(dst, RDX);
                self.a.store_low(n as u8, Rm::Mem(d, None, 0), RCX);
            }
            3 => {
                self.a.extend(RCX, Rm::Mem(s, None, 0), 16, false);
                self.a.extend(RAX, Rm::Mem(s, None, 2), 8, false);
                let d = self.int(dst, RDX);
                self.a.store_low(2, Rm::Mem(d, None, 0), RCX);
                self.a.store_low(1, Rm::Mem(d, None, 2), RAX);
            }
            5..=7 => {
                self.a.extend(RCX, Rm::Mem(s, None, 0), 32, false);
                self.a
                    .extend(RAX, Rm::Mem(s, None, (n - 4) as i32), 32, false);
                let d = self.int(dst, RDX);
                self.a.store_low(4, Rm::Mem(d, None, 0), RCX);
                self.a.store_low(4, Rm::Mem(d, None, (n - 4) as i32), RAX);
            }
            8 => {
                self.a.load(RCX, Rm::Mem(s, None, 0));
                let d = self.int(dst, RDX);
                self.a.store(Rm::Mem(d, None, 0), RCX);
            }
            9..=16 => {
                self.a.load(RCX, Rm::Mem(s, None, (n - 8) as i32));
                self.a.load(RAX, Rm::Mem(s, None, 0));
                let d = self.int(dst, RDX);
                self.a.store(Rm::Mem(d, None, 0), RAX);
                self.a.store(Rm::Mem(d, None, (n - 8) as i32), RCX);
            }
            _ => unreachable!(),
        }
    }

    fn inline_equal_literal(&mut self, ptr: Src, n_src: Src, at: usize, len: usize, out: Reg) {
        if matches!(self.at(out), Loc::Gone) {
            return;
        }
        let bytes = &self.m.data[at..at + len];
        let t = self.out(out);
        let l = self.int(n_src, RCX);
        self.a.alu_imm(true, Alu::Cmp, Rm::Reg(l), len as i32);
        let ne = self.a.branch(cc::NE);
        let p = self.int(ptr, RAX);
        match len {
            1 => self.a.cmp_byte(Rm::Mem(p, None, 0), bytes[0]),
            2 => {
                let w = u16::from_le_bytes([bytes[0], bytes[1]]);
                self.a.extend(RCX, Rm::Mem(p, None, 0), 16, false);
                self.a.alu_imm(false, Alu::Cmp, Rm::Reg(RCX), i32::from(w));
            }
            3 => {
                let w = u16::from_le_bytes([bytes[0], bytes[1]]);
                self.a.extend(RCX, Rm::Mem(p, None, 0), 16, false);
                self.a.alu_imm(false, Alu::Xor, Rm::Reg(RCX), i32::from(w));
                self.a.extend(RDX, Rm::Mem(p, None, 2), 8, false);
                self.a
                    .alu_imm(false, Alu::Xor, Rm::Reg(RDX), i32::from(bytes[2]));
                self.a.alu(false, Alu::Or, RCX, Rm::Reg(RDX));
            }
            4 => {
                let v = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
                self.a.extend(RCX, Rm::Mem(p, None, 0), 32, false);
                self.a.alu_imm(false, Alu::Cmp, Rm::Reg(RCX), v as i32);
            }
            5..=7 => {
                let lo = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
                let hi = u32::from_le_bytes(bytes[len - 4..].try_into().unwrap());
                self.a.extend(RCX, Rm::Mem(p, None, 0), 32, false);
                self.a
                    .extend(RDX, Rm::Mem(p, None, (len - 4) as i32), 32, false);
                self.a.imm(RAX, u64::from(lo));
                self.a.alu(false, Alu::Xor, RCX, Rm::Reg(RAX));
                self.a.imm(RAX, u64::from(hi));
                self.a.alu(false, Alu::Xor, RDX, Rm::Reg(RAX));
                self.a.alu(false, Alu::Or, RCX, Rm::Reg(RDX));
            }
            8 => {
                let v = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
                self.a.load(RCX, Rm::Mem(p, None, 0));
                self.a.imm(RDX, v);
                self.a.alu(true, Alu::Cmp, RCX, Rm::Reg(RDX));
            }
            9..=16 => {
                let lo = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
                let hi = u64::from_le_bytes(bytes[len - 8..].try_into().unwrap());
                self.a.load(RCX, Rm::Mem(p, None, 0));
                self.a.load(RDX, Rm::Mem(p, None, (len - 8) as i32));
                self.a.imm(RAX, lo);
                self.a.alu(true, Alu::Xor, RCX, Rm::Reg(RAX));
                self.a.imm(RAX, hi);
                self.a.alu(true, Alu::Xor, RDX, Rm::Reg(RAX));
                self.a.alu(true, Alu::Or, RCX, Rm::Reg(RDX));
            }
            _ => unreachable!(),
        }
        self.a.setcc(cc::E, RAX);
        self.a.extend(t, Rm::Reg(RAX), 8, false);
        let done = self.a.jump();
        self.a.here(ne);
        self.a.imm(t, 0);
        self.a.here(done);
        self.done(out, t);
    }

    fn host(&mut self, h: Host, args: &[Src], d: &[Reg], const_data: &[Option<usize>]) {
        if h == Host::Copy
            && d.is_empty()
            && let [src, Src::K(n @ 0..=16), dst] = *args
        {
            return self.inline_copy(src, n, dst);
        }
        if h == Host::Equal
            && let ([pa, na, pb, nb], [out]) = (args, d)
        {
            if let Some((at, len)) = literal_data(*pa, *na, const_data, self.m.data.len()) {
                return self.inline_equal_literal(*pb, *nb, at, len, *out);
            }
            if let Some((at, len)) = literal_data(*pb, *nb, const_data, self.m.data.len()) {
                return self.inline_equal_literal(*pa, *na, at, len, *out);
            }
        }
        if let Host::Native(k) = h {
            return self.native(k, args, d);
        }
        let private = self.regs.threaded
            && matches!(h, Host::Parse(_) | Host::Cut | Host::Key | Host::KeyAny);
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
        if let Host::Parts(f) = h {
            let to = [RDX, 8].map(Loc::R);
            self.copy(&[(to[0], self.src(args[0])), (to[1], self.src(args[1]))]);
            self.a
                .lea(true, RCX, Rm::Sym(CODE, self.starts[f as usize] as i32));
        } else if let Host::Sys(Sys::Launch) = h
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

    #[inline(never)]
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

    #[inline(never)]
    fn leave(&mut self) {
        for (i, l) in self.regs.keep.clone().into_iter().enumerate() {
            let at = Rm::Mem(RSP, None, (32 + 8 * self.regs.slots) as i32 + 16 * i as i32);
            match l {
                Loc::R(r) => self.a.load(r, at),
                Loc::X(x) => self.a.restore(x, at),
                _ => {}
            }
        }
        if self.regs.frame != 0 {
            self.a
                .alu_imm(true, Alu::Add, Rm::Reg(RSP), self.regs.frame as i32);
        }
        self.a.code.push(0xc3);
    }

    fn function(&mut self, index: usize) -> Option<()> {
        let Plan {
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
        } = self.regs.plan(self.m, index)?;
        let mut moves_at = vec![false; ops.len() + 1];
        for m in &moves {
            if m.0 <= ops.len() {
                moves_at[m.0] = true;
            }
        }
        let const_data = const_data_regs(&self.m.funcs[index].params, &ops, self.m.regs.len());
        let div_from_rax = div_from_rax_table(&ops, &dead, &moves_at);
        let mut changes_at = moves.into_iter().peekable();
        let n = ops.len();
        // Prologue.
        self.a.align(16);
        self.starts[index] = self.a.code.len();
        if self.regs.frame != 0 {
            // Touch each page in order, so that the guard page can grow.
            for page in 1..=self.regs.frame / 4096 {
                self.a
                    .alu_imm(true, Alu::Or, Rm::Mem(RSP, None, -(4096 * page as i32)), 0);
            }
            self.a
                .alu_imm(true, Alu::Sub, Rm::Reg(RSP), self.regs.frame as i32);
        }
        for (i, l) in self.regs.keep.clone().into_iter().enumerate() {
            let at = Rm::Mem(RSP, None, (32 + 8 * self.regs.slots) as i32 + 16 * i as i32);
            match l {
                Loc::R(r) => self.a.store(at, r),
                Loc::X(x) => self.a.save(at, x),
                _ => {}
            }
        }
        self.copy(&params);
        let mut spots = vec![0; n + 1];
        let mut jumps: Vec<(usize, usize)> = Vec::new();

        let mut call_saves = saves.into_iter();
        let mut skip = 0;
        let mut flags = None;
        let mut range_rax: Option<(Src, u64)> = None;
        // A few instructions that fit one line of the decoded code must not
        // lie across two.
        let small = |k: usize| {
            let end = n.min(k + 8);
            (k..end).any(|i| target(&ops[i]).is_some_and(|t| t + 1 == k || t == k))
        };

        for k in 0..n {
            if k < skip {
                continue;
            }
            let mut copied = false;
            while changes_at.peek().is_some_and(|m| m.0 == k) {
                let (_, i, to, copy) = changes_at.next().unwrap();
                let from = std::mem::replace(&mut self.regs.locs[i], to);
                if copy {
                    copied = true;
                    self.copy(&[(to, from)]);
                }
            }
            // A loop whose test repeats at its end starts after that test.
            let tested = |k: usize| loops[k] && matches!(ops[k], Op::Branch { .. });
            if loops[k] && !tested(k) || k > 0 && tested(k - 1) {
                self.a.align(if small(k) { 32 } else { 16 });
            }
            spots[k] = self.a.code.len();
            let previous = flags
                .take()
                .filter(|_| incoming[k] == 0 && !(k > 0 && tested(k - 1)));
            let prev_rax = range_rax
                .take()
                .filter(|_| !copied && incoming[k] == 0 && !(k > 0 && tested(k - 1)));
            if dead[k] {
                continue;
            }

            let single = |r: Reg| uses[self.regs.local[r as usize] as usize] == 17;
            // A member of a constant set below 64, which the check before proves.
            if let Some(
                [
                    Op::Bin {
                        op: Bin::Shr,
                        ty: Ty::U(64),
                        d: v,
                        a: Src::K(set),
                        b: x @ Src::R(_),
                    },
                    Op::Bin {
                        op: Bin::And,
                        ty: Ty::U(64),
                        d: bit,
                        a: Src::R(y),
                        b: Src::K(1),
                    },
                    Op::Guard {
                        op: Bin::Ne,
                        ty: Ty::U(64),
                        a: Src::R(z),
                        b: Src::K(0),
                        trap,
                    },
                ],
            ) = ops.get(k..k + 3)
                && (v, bit) == (y, z)
                && single(*v)
                && single(*bit)
                && !(heads[k + 1] || heads[k + 2] || moves_at[k + 1] || moves_at[k + 2])
            {
                self.a.imm(RAX, *set);
                let r = self.int(*x, RCX);
                self.a.bt(RAX, r);
                self.traps
                    .push((u64::from(*trap), self.a.branch(cc::AE) as u64));
                skip = k + 3;
                continue;
            }
            if matches!(ops[k], Op::Load { ty: U64, .. })
                && let Some((base, i, alu, target)) =
                    word_step(&ops[k..], |r| uses[self.regs.local[r as usize] as usize])
                && !(k + 1..k + 3 + usize::from(target.is_some()))
                    .any(|p| heads[p] || dead[p] || moves_at[p])
            {
                let mem = self.memory(U64, base, i, 0);
                self.a.alu_imm(true, alu, mem, 1);
                if let Some(to) = target {
                    jumps.push((self.a.branch(cc::NE), to as usize));
                }
                skip = k + 3 + usize::from(target.is_some());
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
                && uses[self.regs.local[d as usize] as usize] == 18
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
                && let Some(exit) = (match ops[k + 1] {
                    Op::Guard {
                        op: Bin::Lt,
                        ty: Ty::U(64),
                        a: Src::R(r),
                        b: Src::K(64),
                        trap,
                    } if r == d => Some(Err(trap)),
                    // On the zero edge BSF leaves the result undefined.
                    Op::Branch {
                        op: Bin::Lt,
                        ty: Ty::U(64),
                        a: Src::R(r),
                        b: Src::K(64),
                        when: false,
                        to,
                    } if r == d && drops[k + 1] => Some(Ok(to)),
                    _ => None,
                })
            {
                let x = self.operand(a, RCX);
                let mut scan = |g: &mut Self, t| {
                    g.a.scan(0xbc, t, x);
                    let at = g.a.branch(cc::E);
                    match exit {
                        Ok(to) => jumps.push((at, to as usize)),
                        Err(trap) => g.traps.push((trap.into(), at as u64)),
                    }
                };
                if k + 2 < n
                    && incoming[k + 2] == 0
                    && changes_at.peek().is_none_or(|m| m.0 != k + 2)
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
                    scan(self, RCX);
                    self.done(d, RCX);
                    let t = self.out(out);
                    self.load(t, self.src(a));
                    self.a.shift(true, Shift::Shr, t, None);
                    self.done(out, t);
                    skip = k + 3;
                } else {
                    let out = self.out(d);
                    scan(self, out);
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
            if let Some((rx, lo)) = prev_rax
                && k + 3 < n
                && !heads[k + 1..k + 4].contains(&true)
                && !dead[k + 1..k + 4].contains(&true)
                && let (
                    Op::Bin {
                        op: Bin::Mul,
                        ty: Ty::U(64),
                        d: tmp,
                        a: acc,
                        b: Src::K(10),
                    },
                    Op::Bin {
                        op: Bin::Sub,
                        ty: Ty::U(8),
                        d: dig,
                        a: src_c,
                        b: Src::K(sub_lo),
                    },
                    Op::Cast {
                        from: Ty::U(8),
                        to: Ty::U(64),
                        d: wide,
                        a: Src::R(dig_r),
                    },
                    Op::Bin {
                        op: Bin::Add,
                        ty: Ty::U(64),
                        d: out,
                        a: add_a,
                        b: add_b,
                    },
                ) = (&ops[k], &ops[k + 1], &ops[k + 2], &ops[k + 3])
                && *src_c == rx
                && *sub_lo == lo
                && *dig_r == *dig
                && single(*tmp)
                && single(*dig)
                && single(*wide)
                && matches!((*add_a, *add_b), (Src::R(p), Src::R(q)) | (Src::R(q), Src::R(p)) if p == *tmp && q == *wide)
                && let Loc::R(ar) = self.src(*acc)
            {
                let t = self.out(*out);
                self.a.lea(true, t, Rm::Mem(ar, Some((ar, 2)), 0));
                self.a.lea(true, t, Rm::Mem(RAX, Some((t, 1)), 0));
                self.done(*out, t);
                skip = k + 4;
                continue;
            }
            if !heads[k + 1]
                && !dead[k + 1]
                && let Some((d, x, y, off, wide)) = sum_lea(&ops[k..], single)
                && let (Loc::R(xr), Loc::R(yr)) = (self.src(x), self.src(y))
            {
                let t = self.out(d);
                self.a.lea(wide, t, Rm::Mem(yr, Some((xr, 0)), off));
                self.done(d, t);
                skip = k + 2;
                continue;
            }
            if !heads[k + 1]
                && !dead[k + 1]
                && let Some((d, x, y, factor, wide)) = mul_add_lea(&ops[k..], single)
                && let (Loc::R(xr), Loc::R(yr)) = (self.src(x), self.src(y))
            {
                let t = self.out(d);
                if factor == 2 {
                    self.a.lea(wide, t, Rm::Mem(yr, Some((xr, 1)), 0));
                } else {
                    let s = (factor / 2 - 1).trailing_zeros() as u8;
                    if t != yr {
                        self.a.lea(wide, t, Rm::Mem(xr, Some((xr, s)), 0));
                        self.a.lea(wide, t, Rm::Mem(yr, Some((t, 1)), 0));
                    } else {
                        self.a.lea(wide, RAX, Rm::Mem(xr, Some((xr, s)), 0));
                        self.a.lea(wide, t, Rm::Mem(yr, Some((RAX, 1)), 0));
                    }
                }
                self.done(d, t);
                skip = k + 2;
                continue;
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
                if let Some((x, mask, len)) = membership(&ops[k..], &incoming[k..]) {
                    let r = self.int(x, RCX);
                    let exit = match ops.get(k + len) {
                        Some(Op::Jump { to: fail })
                            if incoming[k + len] == 0 && to as usize == k + len + 1 =>
                        {
                            Some(Ok(*fail as usize))
                        }
                        Some(Op::Trap { trap })
                            if incoming[k + len] == 0 && to as usize == k + len + 1 =>
                        {
                            Some(Err(u64::from(*trap)))
                        }
                        _ => None,
                    };
                    // BT masks its index modulo 64.
                    let top = if mask == 0 {
                        0
                    } else {
                        63 - mask.leading_zeros() as i32
                    };
                    self.a.alu_imm(true, Alu::Cmp, Rm::Reg(r), top);
                    let over = self.a.branch(cc::A);
                    self.a.imm(RAX, mask);
                    self.a.bt(RAX, r);
                    match exit {
                        Some(Ok(fail)) => {
                            jumps.push((over, fail));
                            jumps.push((self.a.branch(cc::AE), fail));
                            skip = k + len + 1;
                        }
                        Some(Err(trap)) => {
                            self.traps.push((trap, over as u64));
                            self.traps.push((trap, self.a.branch(cc::AE) as u64));
                            skip = k + len + 1;
                        }
                        None => {
                            jumps.push((over, k + len));
                            jumps.push((self.a.branch(cc::B), to as usize));
                            skip = k + len;
                        }
                    }
                    continue;
                }
                if incoming[k + 1] == 0
                    && let Some((x, lo, width, end, inside)) = range(&ops[k..], k)
                {
                    let r = self.int(x, RAX);
                    self.a.lea(true, RAX, Rm::Mem(r, None, -lo));
                    self.a.alu_imm(true, Alu::Cmp, Rm::Reg(RAX), width);
                    if inside {
                        jumps.push((self.a.branch(cc::BE), end));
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
                        if lo >= 0
                            && width >= 0
                            && lo + width <= 255
                            && matches!(x, Src::R(r) if self.m.regs[r as usize] == Ty::U(8))
                        {
                            range_rax = Some((x, lo as u64));
                        }
                        skip = k + 2;
                    }
                    continue;
                }
                if let Some(sl) = select_index_and_load(&ops, k, &incoming, &dead, &moves_at)
                    && let Loc::R(t_idx) = self.at(sl.idx)
                    && let Loc::R(vo) = self.at(sl.v_other)
                    && let Loc::R(vi) = self.at(sl.v_idx)
                    && t_idx != vo
                    && t_idx != vi
                    && (dead[sl.skip_to - 1]
                        || matches!(self.at(sl.dst), Loc::R(t_dst) if t_dst != t_idx))
                    && let Op::Branch {
                        op, ty, a, b, when, ..
                    } = ops[k]
                {
                    let c = self.compare(op, ty, a, b);
                    let cond = c ^ u8::from(when);
                    self.a.cmov(cond, t_idx, self.rm(self.at(sl.other)));
                    if !dead[sl.skip_to - 1]
                        && let Loc::R(t_dst) = self.at(sl.dst)
                    {
                        if t_dst == vo {
                            self.a.cmov(cond ^ 1, t_dst, Rm::Reg(vi));
                        } else {
                            if t_dst != vi {
                                self.a.load(t_dst, Rm::Reg(vi));
                            }
                            self.a.cmov(cond, t_dst, Rm::Reg(vo));
                        }
                    }
                    if let Some((lim, trap)) = sl.recheck_guard {
                        let gc = self.compare(Bin::Lt, Ty::U(64), Src::R(sl.idx), lim);
                        self.traps.push((trap, self.a.branch(gc ^ 1) as u64));
                    }
                    if incoming[k + 2] == 0 {
                        skip = sl.skip_to;
                    } else {
                        // A side edge (e.g. missing right child) still enters the shared Guard/Load.
                        jumps.push((self.a.jump(), sl.skip_to));
                        skip = k + 2;
                    }
                    continue;
                }
                if to as usize == k + 2
                    && incoming[k + 1] == 0
                    && !dead[k + 1]
                    && let Op::Set { d, s: Src::R(src) } = ops[k + 1]
                    && !indexed_after(&ops[k + 1], &ops[k + 2..])
                    && let Loc::R(t) = self.at(d)
                    && let Op::Branch {
                        op, ty, a, b, when, ..
                    } = ops[k]
                    && !ty.float()
                {
                    let c = self.compare(op, ty, a, b);
                    self.a.cmov(c ^ u8::from(when), t, self.rm(self.at(src)));
                    skip = k + 2;
                    // The same test can move more values.
                    while let Some(
                        [
                            Op::Branch {
                                op: o,
                                ty: u,
                                a: x,
                                b: y,
                                when,
                                to,
                            },
                            Op::Set { d, s: Src::R(src) },
                        ],
                    ) = ops.get(skip..skip + 2)
                        && (*o, *u, *x, *y) == (op, ty, a, b)
                        && *to as usize == skip + 2
                        && incoming[skip + 1] == 0
                        && incoming[skip] <= 1
                        && !loops[skip]
                        && !dead[skip + 1]
                        && !moves_at[skip]
                        && !moves_at[skip + 1]
                        && let Op::Set { d: last, .. } = ops[skip - 1]
                        && Src::R(last) != a
                        && Src::R(last) != b
                        && let Loc::R(t) = self.at(*d)
                    {
                        self.a.cmov(c ^ u8::from(*when), t, self.rm(self.at(*src)));
                        skip += 2;
                    }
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
                    && !indexed_after(&ops[k + 1], &ops[end..])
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
                let s = call_saves.next().unwrap();
                if inline_host_kind(&ops[k], &const_data, self.m.data.len()) {
                    0
                } else {
                    s
                }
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
                Op::Bin {
                    op: Bin::Div, d, ..
                } if div_from_rax[k] => self.done(*d, RAX),
                Op::Bin { op, ty, d, a, b } => self.bin(*op, *ty, *d, *a, *b),
                Op::Un { op, ty, d, a } => self.un(*op, *ty, *d, *a),
                Op::Cast { from, to, d, a } => self.cast(*from, *to, *d, *a),
                // The result follows its own test.
                Op::Guard {
                    op: test @ (Bin::Adds | Bin::Subs | Bin::Muls),
                    a,
                    b,
                    trap,
                    ..
                } if !heads[k + 1]
                    && !dead[k + 1]
                    && changes_at.peek().is_none_or(|m| m.0 != k + 1)
                    && let Op::Bin {
                        op,
                        ty: Ty::I(64),
                        d,
                        a: x,
                        b: y,
                    } = &ops[k + 1]
                    && op.exact() == *test
                    && matches!(op, Bin::Add | Bin::Sub | Bin::Mul)
                    && (a, b) == (x, y) =>
                {
                    let (mut a, mut b) = (*a, *b);
                    let out = Loc::R(self.out(*d));
                    if *op != Bin::Sub && (matches!(a, Src::K(_)) || self.src(b) == out) {
                        (a, b) = (b, a);
                    }
                    let t = if self.src(b) == out && self.src(a) != out {
                        RAX
                    } else {
                        self.out(*d)
                    };
                    self.load(t, self.src(a));
                    self.sum(*test, t, b);
                    self.done(*d, t);
                    self.traps
                        .push((u64::from(*trap), self.a.branch(cc::O) as u64));
                    skip = k + 2;
                }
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
                    // Duplicate a two-op `i += 1; if i < end goto head` loop latch
                    // to remove the extra unconditional jump on hot if/else arms.
                    if to > k
                        && to + 1 < n
                        && !moves_at[to]
                        && !moves_at[to + 1]
                        && let Some(Op::Bin {
                            op: Bin::Add,
                            ty: Ty::U(64),
                            d: r,
                            a: Src::R(r2),
                            b: Src::K(1),
                        }) = ops.get(to)
                        && r == r2
                        && matches!(self.at(*r), Loc::R(_))
                        && let Some(Op::Branch {
                            op: Bin::Lt,
                            ty: Ty::U(64),
                            a: Src::R(r3),
                            b: lim,
                            when: true,
                            to: head,
                        }) = ops.get(to + 1)
                        && r3 == r
                        && *lim != Src::R(*r)
                        && (*head as usize) <= k
                        && matches!(self.src(*lim), Loc::R(_) | Loc::K(_))
                        && !loops[to]
                        && incoming[to + 1] == 0
                    {
                        let r = *r;
                        self.bin(Bin::Add, Ty::U(64), r, Src::R(r), Src::K(1));
                        let c = self.compare(Bin::Lt, Ty::U(64), Src::R(r), *lim);
                        jumps.push((self.a.branch(c), *head as usize));
                        if to + 2 != k + 1 {
                            jumps.push((self.a.jump(), to + 2));
                        }
                        continue;
                    }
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
                // The sum may only replace its target if it fits.
                Op::Branch {
                    op: Bin::Adds,
                    a,
                    b,
                    when: false,
                    to,
                    ..
                } if incoming[k + 1] == 0
                    && !dead[k + 1]
                    && changes_at.peek().is_none_or(|m| m.0 != k + 1)
                    && let Op::Bin {
                        op: Bin::Add,
                        ty: Ty::I(64),
                        d,
                        a: x,
                        b: y,
                    } = &ops[k + 1]
                    && (a, b) == (x, y) =>
                {
                    self.load(RAX, self.src(*a));
                    self.sum(Bin::Adds, RAX, *b);
                    jumps.push((self.a.branch(cc::O), *to as usize));
                    self.done(*d, RAX);
                    skip = k + 2;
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
                        jumps.push((self.a.branch(c), *to as usize));
                        continue;
                    }
                    for at in self.test(*op, *ty, *a, *b, *when) {
                        jumps.push((at, *to as usize));
                    }
                }
                Op::Addr { d, at, data } => {
                    let t = self.out(*d);
                    let from = if *data {
                        Rm::Sym(DATA, *at as i32)
                    } else if self.regs.split {
                        self.a.own(t);
                        Rm::Mem(t, None, *at as i32)
                    } else {
                        Rm::Sym(STORAGE, *at as i32)
                    };
                    self.a.lea(true, t, from);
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
                    let threaded = self.regs.threaded;
                    let outgoing = |l| match l {
                        Loc::A(i) if threaded => Loc::S(i),
                        _ => l,
                    };
                    let places = self.regs.places(types.into_iter(), &INT_ARGS);
                    let moves: Vec<_> = places
                        .into_iter()
                        .map(outgoing)
                        .zip(args.iter().map(|s| self.src(*s)))
                        .collect();
                    self.copy(&moves);
                    let at = self.a.call();
                    self.calls.push((at, *f));
                    let types: Vec<bool> = callee.returns.iter().map(|t| t.float()).collect();
                    let places = self.regs.places(types.into_iter(), &INT_RETS);
                    let moves: Vec<_> = d
                        .iter()
                        .map(|r| self.at(*r))
                        .zip(places.into_iter().map(outgoing))
                        .collect();
                    self.copy(&moves);
                }
                Op::Host { h, args, d } => self.host(*h, args, d, &const_data),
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
    pub buffered: bool,
    /// Use the population count instruction.
    pub popcnt: bool,
    pub linux: bool,
    pub mac: bool,
}

fn generator(m: &Module, popcnt: bool) -> Gen<'_> {
    Gen::new(m, popcnt, &MACHINE)
}
/// None when one frame is too large, or when the linker declines.
pub fn compile(m: &Module, config: &Config) -> Option<link::Image> {
    let mut g = generator(m, config.popcnt);
    g.regs.vector = !config.mac;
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
    if !config.mac && std::env::var_os("LARP_NO_AVX2").is_some() {
        let f = g.symbol("host_baseline");
        g.a.call_symbol(f);
    }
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
    // On Unix a recursive program brings its own stack.
    let deep = (config.linux || config.mac) && m.funcs.iter().any(|f| f.group != 0);
    let pages = deep.then(|| {
        g.a.imm(RCX, 1);
        g.a.code.len() - 4
    });
    if deep {
        let f = g.symbol("host_stack");
        g.a.call_symbol(f);
        g.a.load(RSP, Rm::Reg(RAX));
    }
    let reserve = g.regs.split.then(|| {
        g.a.lea(true, RCX, Rm::Sym(STORAGE, 0));
        g.a.imm(RDX, m.storage.max(1).into());
        g.a.imm(8, 1);
        let at = g.a.code.len() - 4;
        let f = g.symbol("host_threads");
        g.a.call_symbol(f);
        at
    });
    if m.arena() != 0 {
        g.a.lea(true, RCX, Rm::Sym(STORAGE, 0));
        g.a.imm(RDX, m.arena());
        let f = g.symbol("host_arena");
        g.a.call_symbol(f);
    }
    let at = g.a.call();
    g.calls.push((at, m.entry));
    g.a.extend(RCX, Rm::Reg(RAX), 32, false);
    let f = g.symbol("host_exit");
    g.a.call_symbol(f);

    let entry_end = g.a.code.len() as u32;

    for i in order(m) {
        g.function(i)?;
    }
    // Services need a part of the stack too, and a worker can need the most.
    let most = (0..m.funcs.len()).map(|f| g.regs.depth(m, f)).max()?;
    let services = if m.natives.is_empty() {
        256 << 10
    } else {
        1 << 20
    };
    let stack = (most + services).next_multiple_of(1 << 16);
    if let Some(at) = pages {
        g.a.code[at..at + 4].copy_from_slice(&((stack >> 12) as u32).to_le_bytes());
    }
    if let Some(at) = reserve {
        let stack = u32::try_from(stack).ok()?;
        g.a.code[at..at + 4].copy_from_slice(&stack.to_le_bytes());
    }
    for (at, f) in std::mem::take(&mut g.calls) {
        g.a.point(at, g.starts[f as usize]);
    }

    // One short block per trap that code can reach.

    let mut ends = Vec::new();
    let mut last = 0;
    let texts = traps(m, std::mem::take(&mut g.traps), |first, at| {
        if let Some(offset) = first {
            last = g.a.code.len();
            g.a.lea(true, RCX, Rm::Sym(TEXTS, offset));
            ends.push(g.a.jump());
        }
        g.a.point(at, last);
    })?;
    for at in &ends {
        g.a.here(*at);
    }
    if !ends.is_empty() {
        g.a.extend(RDX, Rm::Mem(RCX, None, -1), 8, false);
        g.a.alu_imm(true, Alu::And, Rm::Reg(RSP), -16);
        g.a.alu_imm(true, Alu::Sub, Rm::Reg(RSP), 32);
        let f = g.symbol(if g.regs.split {
            "part_trap"
        } else {
            "host_trap"
        });
        g.a.call_symbol(f);
    }

    g.a.finish(CODE);
    let mut object = object(
        m,
        g.a.code,
        g.a.relocs,
        g.consts,
        texts,
        g.regs.area,
        g.symbols,
    );
    if config.mac {
        return link::mac_x64(object);
    }
    object.entry(entry_end, 40);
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
    for o in objects.iter_mut().skip(1).filter(|_| !config.linux) {
        o.io(config.buffered || config.max_output.is_some(), m.threads());
    }
    let mut image = link::link(&objects, entry, config.linux)?;
    image.stack = stack.max(image.stack);
    Some(image)
}

fn shift_add_sub(k: u64, whole: bool) -> Option<(u8, bool)> {
    let limit = if whole { 64 } else { 32 };
    if k >= 7 && k.wrapping_add(1).is_power_of_two() {
        let sh = k.wrapping_add(1).trailing_zeros() as u8;
        return (sh < limit).then_some((sh, true));
    }
    if k >= 17 && (k - 1).is_power_of_two() {
        let sh = (k - 1).trailing_zeros() as u8;
        return (sh < limit).then_some((sh, false));
    }
    None
}

// For even non-power-of-two u64 divisors by = odd * 2^k (k >= 1, odd >= 3),
// shifting right by k guarantees x >> k < 2^(64-k), so odd's round-up magic
// fits in 64 bits and needs no overflow fixup for any u64 dividend.
fn even_div_magic(by: u64) -> Option<(u8, u64, u8)> {
    let k = by.trailing_zeros() as u8;
    if k == 0 || by.is_power_of_two() {
        return None;
    }
    let odd = by >> k;
    let s = odd.ilog2() as u8;
    let m = ((1u128 << (64 + u32::from(s))) / u128::from(odd)) + 1;
    Some((k, m as u64, s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_owner_test_requires_the_same_word_and_no_other_users() {
        let mut ops = [
            Op::Load {
                ty: U64,
                d: 1,
                base: Src::R(0),
                i: Src::K(0),
            },
            Op::Bin {
                op: Bin::Sub,
                ty: U64,
                d: 2,
                a: Src::R(1),
                b: Src::K(1),
            },
            Op::Store {
                ty: U64,
                base: Src::R(0),
                i: Src::K(0),
                v: Src::R(2),
            },
            Op::Branch {
                op: Bin::Ne,
                ty: U64,
                a: Src::R(2),
                b: Src::K(0),
                when: true,
                to: 8,
            },
        ];
        let uses = |r| if r == 1 { 17 } else { 18 };
        assert_eq!(word_step(&ops, uses).unwrap().3, Some(8));
        assert!(word_step(&ops, |_| 19).is_none());
        if let Op::Store { i, .. } = &mut ops[2] {
            *i = Src::K(1);
        }
        assert!(word_step(&ops, uses).is_none());
    }

    #[test]
    fn membership_stops_before_a_label_or_large_key() {
        let eq = |v| Op::Branch {
            op: Bin::Eq,
            ty: Ty::U(64),
            a: Src::R(0),
            b: Src::K(v),
            when: true,
            to: 4,
        };
        let ops = [eq(0), eq(63), eq(7), eq(64), Op::Exit { v: Src::K(0) }];
        assert_eq!(
            membership(&ops, &[0; 5]),
            Some((Src::R(0), (1 << 63) | 129, 3))
        );
        assert_eq!(membership(&ops, &[0, 0, 1, 0, 0]), None);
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
        let select = Op::Set { d: 1, s: Src::R(3) };
        assert!(indexed_after(&select, &[load(1)]));
        assert!(!indexed_after(&select, &[load(3)]));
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
    fn bit_scan_needs_the_width_only_on_a_live_zero_edge() {
        for live in [true, false] {
            let f = Func {
                params: vec![0],
                returns: vec![Ty::U(64)],
                ops: vec![
                    Op::Un {
                        op: Un::Ctz,
                        ty: Ty::U(64),
                        d: 1,
                        a: Src::R(0),
                    },
                    Op::Branch {
                        op: Bin::Lt,
                        ty: Ty::U(64),
                        a: Src::R(1),
                        b: Src::K(64),
                        when: false,
                        to: 3,
                    },
                    Op::Ret {
                        v: Box::new([Src::R(1)]),
                    },
                    Op::Ret {
                        v: Box::new([if live { Src::R(1) } else { Src::K(0) }]),
                    },
                ],
                ..Func::default()
            };
            let m = Module {
                funcs: vec![f],
                regs: vec![Ty::U(64); 2],
                ..Module::default()
            };
            let mut g = generator(&m, false);
            g.function(0).unwrap();
            assert_eq!(g.a.code.windows(2).any(|w| w == [0x0f, 0x44]), live);
        }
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
        assert!(g.regs.locs.iter().all(|l| matches!(l, Loc::R(_))));
        assert_eq!(g.regs.slots, 2);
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

    #[test]
    fn branchless_add_arm_for_narrow_and_wide_types() {
        let add = Op::Bin {
            op: Bin::Add,
            ty: Ty::U(8),
            d: 1,
            a: Src::R(0),
            b: Src::K(48),
        };
        let sub = Op::Bin {
            op: Bin::Sub,
            ty: Ty::U(64),
            d: 1,
            a: Src::K(0),
            b: Src::K(4),
        };
        assert!(matches!(
            Arm::parse(&[add], |_| true),
            Some((1, Arm::Add(Src::R(0), 48, Ty::U(8))))
        ));
        assert!(matches!(
            Arm::parse(&[sub], |_| true),
            Some((1, Arm::Add(Src::K(0), -4, Ty::U(64))))
        ));
    }

    #[test]
    fn negative_index_displacement() {
        let sub = Op::Bin {
            op: Bin::Sub,
            ty: Ty::U(64),
            d: 1,
            a: Src::R(0),
            b: Src::K(1),
        };
        let mut load = Op::Load {
            ty: Ty::U(32),
            d: 2,
            base: Src::R(3),
            i: Src::R(1),
        };
        assert_eq!(displacement(&sub, &mut load, |r| r == 1), Some(-4));
        assert!(matches!(load, Op::Load { i: Src::R(0), .. }));
    }

    #[test]
    fn fuse_two_sums_into_lea() {
        let sum = |d, a, b| Op::Bin {
            op: Bin::Add,
            ty: Ty::U(64),
            d,
            a,
            b,
        };
        let ops = |k| [sum(1, Src::K(k), Src::R(0)), sum(2, Src::R(2), Src::R(1))];
        let one = |r| r == 1;
        assert_eq!(
            sum_lea(&ops(1), one),
            Some((2, Src::R(0), Src::R(2), 1, true))
        );
        assert_eq!(sum_lea(&ops(1), |_| false), None);
        assert_eq!(sum_lea(&ops(1 << 40), one), None);
        let twice = [sum(1, Src::R(0), Src::K(1)), sum(2, Src::R(1), Src::R(1))];
        assert_eq!(sum_lea(&twice, one), None);
    }

    #[test]
    fn fuse_mul_add_into_lea() {
        let ops = [
            Op::Bin {
                op: Bin::Mul,
                ty: Ty::U(64),
                d: 1,
                a: Src::R(0),
                b: Src::K(10),
            },
            Op::Bin {
                op: Bin::Add,
                ty: Ty::U(64),
                d: 0,
                a: Src::R(1),
                b: Src::R(2),
            },
        ];
        assert_eq!(
            mul_add_lea(&ops, |r| r == 1),
            Some((0, Src::R(0), Src::R(2), 10, true))
        );
        assert_eq!(mul_add_lea(&ops, |_| false), None);
    }

    #[test]
    fn even_divisor_strips_trailing_zeros() {
        let cases = [
            6u64,
            10,
            12,
            24,
            60,
            500,
            1000,
            10000,
            120000,
            990000,
            3000000,
            2 * u32::MAX as u64,
            (1u64 << 63) - 2,
            u64::MAX - 1,
        ];
        for by in cases {
            let (k, m, s) = even_div_magic(by).unwrap();
            for x in [
                0u64,
                1,
                by - 1,
                by,
                by + 1,
                2 * by - 1,
                1u64 << 32,
                1u64 << 63,
                u64::MAX - by,
                u64::MAX - 1,
                u64::MAX,
            ] {
                let q = (((u128::from(x >> k)) * u128::from(m)) >> (64 + u32::from(s))) as u64;
                assert_eq!(q, x / by, "by={by} x={x}");
            }
        }
        assert_eq!(even_div_magic(7), None);
        assert_eq!(even_div_magic(64), None);
    }

    #[test]
    fn shift_add_sub_multipliers() {
        assert_eq!(shift_add_sub(31, true), Some((5, true)));
        assert_eq!(shift_add_sub(33, true), Some((5, false)));
        assert_eq!(shift_add_sub(127, false), Some((7, true)));
        assert_eq!(shift_add_sub(257, false), Some((8, false)));
        assert_eq!(shift_add_sub(u32::MAX as u64, true), Some((32, true)));
        assert_eq!(shift_add_sub(u32::MAX as u64, false), None);
        assert_eq!(shift_add_sub(10, true), None);
    }

    #[test]
    fn select_index_and_value_without_reload() {
        let ops = [
            Op::Branch {
                op: Bin::Lt,
                ty: Ty::U(64),
                a: Src::R(2),
                b: Src::K(100),
                when: false,
                to: 9,
            },
            Op::Load {
                ty: Ty::U(64),
                d: 3,
                base: Src::R(0),
                i: Src::R(2),
            },
            Op::Guard {
                op: Bin::Lt,
                ty: Ty::U(64),
                a: Src::R(1),
                b: Src::K(100),
                trap: 0,
            },
            Op::Load {
                ty: Ty::U(64),
                d: 4,
                base: Src::R(0),
                i: Src::R(1),
            },
            Op::Branch {
                op: Bin::Gt,
                ty: Ty::U(64),
                a: Src::R(3),
                b: Src::R(4),
                when: false,
                to: 6,
            },
            Op::Set { d: 1, s: Src::R(2) },
            Op::Guard {
                op: Bin::Lt,
                ty: Ty::U(64),
                a: Src::R(1),
                b: Src::K(100),
                trap: 1,
            },
            Op::Load {
                ty: Ty::U(64),
                d: 4,
                base: Src::R(0),
                i: Src::R(1),
            },
            Op::Exit { v: Src::R(4) },
        ];
        let sl = select_index_and_load(&ops, 4, &[0; 9], &[false; 9], &[false; 10]).unwrap();
        assert_eq!(sl.v_other, 3);
        assert_eq!(sl.v_idx, 4);
        assert_eq!(sl.idx, 1);
        assert_eq!(sl.other, 2);
        assert_eq!(sl.dst, 4);
        assert_eq!(sl.skip_to, 8);
    }

    #[test]
    fn div_reuses_rax_after_matching_rem_loop() {
        let ops = [
            Op::Bin {
                op: Bin::Rem,
                ty: Ty::U(64),
                d: 2,
                a: Src::R(0),
                b: Src::R(1),
            },
            Op::Branch {
                op: Bin::Ne,
                ty: Ty::U(64),
                a: Src::R(2),
                b: Src::K(0),
                when: true,
                to: 6,
            },
            Op::Bin {
                op: Bin::Div,
                ty: Ty::U(64),
                d: 0,
                a: Src::R(0),
                b: Src::R(1),
            },
            Op::Bin {
                op: Bin::Rem,
                ty: Ty::U(64),
                d: 3,
                a: Src::R(0),
                b: Src::R(1),
            },
            Op::Branch {
                op: Bin::Eq,
                ty: Ty::U(64),
                a: Src::R(3),
                b: Src::K(0),
                when: true,
                to: 2,
            },
            Op::Jump { to: 6 },
            Op::Exit { v: Src::R(0) },
        ];
        let table = div_from_rax_table(&ops, &[false; 7], &[false; 8]);
        assert!(table[2]);
        assert!(!table[0]);
    }
}
