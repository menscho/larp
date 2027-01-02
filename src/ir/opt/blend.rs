//! Loops that sort bytes into two classes, such as the digits and separators
//! of a number. Text decides the branch, so it is mispredicted at the end of
//! every number. Both arms run instead, and conditional moves keep the results
//! of one.
use super::*;
use Bin::*;

const BYTE: Ty = Ty::U(8);
/// More work than this costs as much as the branch.
const MOST: usize = 8;

pub(super) fn blend(m: &mut Module) {
    for f in &mut m.funcs {
        let mut at = 0;
        while at < f.ops.len() {
            if let Some((end, new)) = merge(&f.ops, at, &mut m.regs) {
                let shift = new.len() as i64 - (end - at) as i64;
                for op in &mut f.ops {
                    if let Some(t) = target(op)
                        && *t as usize >= end
                    {
                        *t = (i64::from(*t) + shift) as u32;
                    }
                }
                f.ops.splice(at..end, new);
            }
            at += 1;
        }
    }
}

/// The bytes for which a run of branches on `c` ends at `to`, and its end.
fn sieve(ops: &[Op], mut at: usize, c: Reg, to: usize) -> ([bool; 256], usize) {
    let mut gone = [false; 256];
    while let Some(Op::Branch {
        op,
        ty: BYTE,
        a: R(r),
        b: K(k),
        when,
        to: t,
    }) = ops.get(at)
        && (*r, *t as usize) == (c, to)
    {
        for (v, gone) in gone.iter_mut().enumerate() {
            *gone |= (bin(*op, BYTE, v as u64, *k) != 0) == *when;
        }
        at += 1;
    }
    (gone, at)
}
fn range(of: &[bool; 256]) -> Option<(u64, u64)> {
    let lo = of.iter().position(|v| *v)?;
    let hi = of.iter().rposition(|v| *v)?;
    (of[lo..=hi].iter().all(|v| *v)).then_some((lo as u64, hi as u64))
}
fn cheap(op: &Op) -> bool {
    match op {
        Op::Set { .. } => true,
        Op::Cast { from, to, .. } => !from.float() && !to.float(),
        Op::Bin { op, ty, b, .. } => {
            !ty.float()
                && match op {
                    Add | Sub | And | Or | Xor => true,
                    Mul | Shl | Shr => matches!(b, K(1..=63)),
                    _ => false,
                }
        }
        _ => false,
    }
}

fn merge(ops: &[Op], at: usize, regs: &mut Vec<Ty>) -> Option<(usize, Vec<Op>)> {
    let Op::Branch {
        ty: BYTE,
        a: R(c),
        b: K(_),
        to,
        ..
    } = ops[at]
    else {
        return None;
    };
    let other = to as usize;
    let (second, first) = sieve(ops, at, c, other);
    if other <= first || other > first + MOST + 1 {
        return None;
    }
    let Op::Jump { to } = ops[other - 1] else {
        return None;
    };
    let end = to as usize;
    // The other arm can begin with a check of the remaining bytes.
    let mut from = other;
    let mut valid = [true; 256];
    let mut trap = None;
    if let Some(Op::Branch { to, .. }) = ops.get(other) {
        let (fine, stop) = sieve(ops, other, c, *to as usize);
        let Some(Op::Trap { trap: t }) = ops.get(stop) else {
            return None;
        };
        if *to as usize != stop + 1 {
            return None;
        }
        trap = Some(*t);
        from = stop + 1;
        for (v, valid) in valid.iter_mut().enumerate() {
            *valid = !second[v] || fine[v];
        }
    }
    if end <= from || end > ops.len() {
        return None;
    }
    let arms = [first..other - 1, from..end];
    let work: usize = arms.iter().map(|a| a.len()).sum();
    // Only a byte that the loop itself reads is hard to predict.
    let near = ops[at.saturating_sub(4)..at]
        .iter()
        .any(|o| matches!(o, Op::Load { ty: BYTE, d, .. } if *d == c));
    let back = ops[end..]
        .iter()
        .take(4)
        .any(|o| matches!(o, Op::Branch { to, .. } if (*to as usize) < at));
    let entered = |t: usize| t > at && t < end;
    if work > MOST
        || !near
        || !back
        || !arms.iter().all(|a| ops[a.clone()].iter().all(cheap))
        || (ops.iter().enumerate()).any(|(i, o)| {
            (i < at || i >= end)
                && matches!(o, Op::Jump { to } | Op::Branch { to, .. } if entered(*to as usize))
        })
    {
        return None;
    }
    let mut first_class = second.map(|v| !v);
    let swap = range(&first_class).is_none();
    if swap {
        first_class = second;
    }
    let (lo, hi) = range(&first_class)?;

    let mut out = Vec::new();
    let mut fresh = |ty| {
        regs.push(ty);
        regs.len() as Reg - 1
    };
    if let Some(trap) = trap {
        let guard = |op, ty, a, b| Op::Guard { op, ty, a, b, trap };
        if let Some((lo, hi)) = range(&valid) {
            out.push(guard(Ge, BYTE, R(c), K(lo)));
            out.push(guard(Le, BYTE, R(c), K(hi)));
        } else {
            if valid[64..].iter().any(|v| *v) {
                return None;
            }
            let set = (0..64).fold(0, |s, i| s | u64::from(valid[i]) << i);
            let (d, e) = (fresh(U64), fresh(U64));
            out.push(guard(Le, BYTE, R(c), K(63)));
            out.push(math(Shr, U64, d, K(set), R(c)));
            out.push(math(And, U64, e, R(d), K(1)));
            out.push(guard(Ne, U64, R(e), K(0)));
        }
    }
    let d = fresh(U64);
    out.push(math(Sub, U64, d, R(c), K(lo)));

    // Each arm works on its own copies.
    let mut results: Vec<(Reg, [Src; 2])> = Vec::new();
    for (side, arm) in arms.into_iter().enumerate() {
        let mut names: Vec<(Reg, Src)> = Vec::new();
        for op in &ops[arm] {
            let mut op = op.clone();
            inputs(&mut op, |s| {
                if let R(r) = s
                    && let Some(new) = names.iter().rfind(|n| n.0 == *r)
                {
                    *s = new.1;
                }
            });
            let mut old = 0;
            writes(&op, |r| old = r);
            // The first class already has this difference, without a wrap.
            let same = (side == usize::from(swap))
                && match op {
                    Op::Bin {
                        op: Sub,
                        ty: BYTE,
                        a,
                        b,
                        ..
                    } => a == R(c) && b == K(lo),
                    Op::Cast {
                        from: BYTE,
                        to: Ty::U(64) | Ty::I(64),
                        a,
                        ..
                    } => a == R(d),
                    _ => false,
                };
            if same {
                names.push((old, R(d)));
                continue;
            }
            if let Op::Set { s, .. } = op {
                names.push((old, s));
                continue;
            }
            let new = fresh(regs_of(&op));
            for d in outputs(&mut op) {
                *d = new;
            }
            names.push((old, R(new)));
            out.push(op);
        }
        for (r, _) in &names {
            if !results.iter().any(|x| x.0 == *r) {
                results.push((*r, [R(*r); 2]));
            }
        }
        for (r, both) in &mut results {
            if let Some(n) = names.iter().rfind(|n| n.0 == *r) {
                both[side] = n.1;
            }
        }
    }
    // Values that only the arms use end there.
    results.retain(|(r, _)| {
        (ops.iter().enumerate()).any(|(i, o)| {
            let mut used = false;
            if i < at || i >= end {
                inputs(&mut o.clone(), |s| used |= *s == R(*r));
            }
            used
        })
    });
    if results.iter().any(|(r, _)| regs[*r as usize].float()) {
        return None;
    }
    let mut fresh = |ty| {
        regs.push(ty);
        regs.len() as Reg - 1
    };
    // Everything is read before the first result is written.
    for (r, both) in &mut results {
        for s in both {
            if *s != R(*r) {
                let d = fresh(U64);
                out.push(Op::Set { d, s: *s });
                *s = R(d);
            }
        }
    }
    let mut sets = Vec::new();
    for (r, [x, y]) in results {
        let [x, y] = if swap { [y, x] } else { [x, y] };
        // Move the other value in, or the first one over the old value.
        let (s, when) = if y == R(r) { (x, false) } else { (y, true) };
        if x != R(r) && y != R(r) {
            out.push(Op::Set { d: r, s: x });
        }
        sets.push((Op::Set { d: r, s }, when));
    }
    for (set, when) in sets {
        out.push(Op::Branch {
            op: Le,
            ty: U64,
            a: R(d),
            b: K(hi - lo),
            when,
            to: (at + out.len() + 2) as u32,
        });
        out.push(set);
    }
    Some((end, out))
}
fn math(op: Bin, ty: Ty, d: Reg, a: Src, b: Src) -> Op {
    Op::Bin { op, ty, d, a, b }
}
fn regs_of(op: &Op) -> Ty {
    match op {
        Op::Cast { to, .. } => *to,
        Op::Bin { ty, .. } => *ty,
        _ => U64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// value = value * 10 + digit, or sum += value and value = 0 after a check.
    fn digits(c: Reg) -> Vec<Op> {
        let branch = |op, b, when, to| Op::Branch {
            op,
            ty: BYTE,
            a: R(c),
            b: K(b),
            when,
            to,
        };
        vec![
            Op::Load {
                ty: BYTE,
                d: 0,
                base: R(5),
                i: R(3),
            },
            branch(Ge, 48, false, 6),
            branch(Le, 57, false, 6),
            math(Mul, U64, 4, R(1), K(10)),
            math(Add, U64, 1, R(4), R(0)),
            Op::Jump { to: 11 },
            branch(Eq, 32, true, 9),
            branch(Eq, 10, true, 9),
            Op::Trap { trap: 7 },
            math(Add, U64, 2, R(2), R(1)),
            Op::Set { d: 1, s: K(0) },
            math(Add, U64, 3, R(3), K(1)),
            Op::Branch {
                op: Lt,
                ty: U64,
                a: R(3),
                b: K(9),
                when: true,
                to: 0,
            },
            Op::Exit { v: R(2) },
        ]
    }

    #[test]
    fn two_classes_of_bytes_need_no_branch() {
        let mut m = Module {
            regs: vec![BYTE, U64, U64, U64, U64, U64, BYTE],
            funcs: vec![Func {
                ops: digits(0),
                ..Func::default()
            }],
            ..Module::default()
        };
        blend(&mut m);
        let ops = &m.funcs[0].ops;
        assert!(
            !ops.iter()
                .any(|o| matches!(o, Op::Jump { .. } | Op::Trap { .. }))
        );
        let set = 1u64 << 32 | 1 << 10 | 0x3ff << 48;
        assert!(
            ops.iter()
                .any(|o| matches!(o, Op::Bin { op: Shr, a: K(s), .. } if *s == set))
        );
        // Each branch left skips a single move, or is the loop.
        for (i, op) in ops.iter().enumerate() {
            if let Op::Branch { to, .. } = op {
                assert!(*to as usize == i + 2 && matches!(ops[i + 1], Op::Set { .. }) || *to == 0);
            }
        }
    }

    #[test]
    fn a_byte_from_elsewhere_keeps_its_branch() {
        let mut regs = vec![BYTE, U64, U64, U64, U64, U64, BYTE];
        assert!(merge(&digits(6), 1, &mut regs).is_none());
        assert_eq!(regs.len(), 7);
    }
}
