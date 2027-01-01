use super::*;
use Bin::*;

fn inverse(op: Bin) -> Bin {
    match op {
        Eq => Ne,
        Ne => Eq,
        Lt => Ge,
        Le => Gt,
        Gt => Le,
        Ge => Lt,
        _ => unreachable!(),
    }
}

fn flag(op: &Op, want: bool, d: Reg) -> Op {
    let Op::Branch {
        op, ty, a, b, when, ..
    } = *op
    else {
        unreachable!()
    };
    Op::Bin {
        op: if when == want { op } else { inverse(op) },
        ty,
        d,
        a,
        b,
    }
}

pub(super) fn select(ops: &mut Vec<Op>, regs: &mut Vec<Ty>, safe: &[bool], uses: &[usize]) {
    let mut incoming = vec![0; ops.len()];
    for op in &mut *ops {
        if let Some(t) = target(op) {
            incoming[*t as usize] += 1;
        }
    }
    let mut keep = vec![true; ops.len()];
    for i in 0..ops.len() {
        let Op::Branch {
            op,
            ty,
            a,
            b,
            when,
            to,
        } = ops[i]
        else {
            continue;
        };
        let t = to as usize;
        if !keep[i] || ty.float() || t <= i || i + 1 >= ops.len() || incoming[i + 1] != 0 {
            continue;
        }
        // A conditional increment where the candidate was computed for
        // another use (often an index comparison).
        if t == i + 2
            && let Op::Jump { to } = ops[i + 1]
        {
            ops[i] = Op::Branch {
                op,
                ty,
                a,
                b,
                when: !when,
                to,
            };
            keep[i + 1] = false;
            continue;
        }
        if t == i + 2
            && let Op::Set { d, s: R(new) } = ops[i + 1]
            && regs[d as usize] == U64
            && increment(&mut ops[..i], &incoming, d, new)
            && incoming[i] == 0
        {
            let r = regs.len() as Reg;
            regs.push(Ty::Bool);
            ops[i] = flag(&ops[i], false, r);
            ops[i + 1] = Op::Bin {
                op: Add,
                ty: U64,
                d,
                a: R(d),
                b: R(r),
            };
            continue;
        }
        if t == i + 3
            && incoming[t] == 1
            && incoming[i + 2] == 0
            && let (Op::Set { d, s: x }, Op::Jump { to }, Op::Set { d: e, s: y }) =
                (&ops[i + 1], &ops[i + 2], &ops[t])
            && d == e
            && *to as usize == t + 1
        {
            let (d, x, y) = (*d, *x, *y);
            let result = if matches!((x, y), (K(1), K(0)) | (K(0), K(1)))
                && !regs[d as usize].float()
            {
                flag(&ops[i], y == K(1), d)
            } else if matches!(op, Lt | Le | Gt | Ge) && ((x == a && y == b) || (x == b && y == a))
            {
                let min = matches!(op, Lt | Le) ^ (x == b) ^ when;
                Op::Bin {
                    op: if min { Min } else { Max },
                    ty,
                    d,
                    a,
                    b,
                }
            } else {
                continue;
            };
            ops[i] = result;
            keep[i + 1..=t].fill(false);
            continue;
        }
        // p || (q && test(load)). The first two comparisons cannot
        // contribute unsigned bounds used to justify the speculative load.
        if t == i + 4
            && i + 6 < ops.len()
            && ty != U64
            && safe[i + 2]
            && incoming[i + 2..i + 7] == [0, 0, 1, 0, 2]
            && let Op::Branch { to: u, ty: t2, .. } = ops[i + 1]
            && u as usize == i + 6
            && !t2.float()
            && t2 != U64
            && let Op::Load { d: r, .. } = ops[i + 2]
            && uses[r as usize] == 1
            && let Op::Branch {
                to: v,
                ty: t3,
                a: x,
                b: y,
                ..
            } = ops[i + 3]
            && v == u
            && !t3.float()
            && (x == R(r) || y == R(r))
            && let Op::Set { d, s: K(1) } = ops[i + 4]
            && !regs[d as usize].float()
            && matches!(ops[i+5],Op::Jump{to} if to as usize==i+7)
            && matches!(ops[i+6],Op::Set{d:e,s:K(0)} if e==d)
        {
            let p = regs.len() as Reg;
            regs.extend([Ty::Bool; 4]);
            ops[i] = flag(&ops[i], true, p);
            ops[i + 1] = flag(&ops[i + 1], false, p + 1);
            ops[i + 3] = flag(&ops[i + 3], false, p + 2);
            ops[i + 4] = Op::Bin {
                op: And,
                ty: Ty::Bool,
                d: p + 3,
                a: R(p + 1),
                b: R(p + 2),
            };
            ops[i + 5] = Op::Bin {
                op: Or,
                ty: Ty::Bool,
                d,
                a: R(p),
                b: R(p + 3),
            };
            keep[i + 6] = false;
        }
    }
    simplify::compact(ops, &keep);
}

fn increment(ops: &mut [Op], incoming: &[usize], d: Reg, new: Reg) -> bool {
    let mut base = None;
    for (i, op) in ops.iter_mut().enumerate().rev().take(12) {
        if incoming[i] != 0
            || matches!(
                op,
                Op::Jump { .. } | Op::Trap { .. } | Op::Ret { .. } | Op::Exit { .. }
            )
        {
            break;
        }
        if base.is_none()
            && let Op::Bin {
                op: Add,
                ty: U64,
                d: r,
                a,
                b: K(1),
            } = *op
            && r == new
            && a != R(new)
            && a != R(d)
        {
            base = Some(a);
            continue;
        }
        if let Op::Set { d: r, s } = *op
            && r == d
        {
            return base == Some(s);
        }
        if outputs(op)
            .iter()
            .any(|&r| r == d || r == new || base == Some(R(r)))
        {
            break;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_orders_and_polarities() {
        for when in [true, false] {
            for (x, y) in [(0, 1), (1, 0)] {
                let mut ops = vec![
                    Op::Branch {
                        op: Lt,
                        ty: U64,
                        a: R(0),
                        b: R(1),
                        when,
                        to: 3,
                    },
                    Op::Set { d: 2, s: R(x) },
                    Op::Jump { to: 4 },
                    Op::Set { d: 2, s: R(y) },
                    Op::Exit { v: R(2) },
                ];
                select(&mut ops, &mut vec![U64; 3], &[false; 5], &[1; 3]);
                let Op::Bin { op, .. } = ops[0] else { panic!() };
                assert_eq!(bin(op, U64, 3, 7), if (x == 0) ^ when { 3 } else { 7 });
            }
        }
    }
}
