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

// A short-circuit expression inlined into a condition need not store
// its Boolean. All paths into the final test must come from this chain.
fn condition(ops: &mut [Op], i: usize, incoming: &mut [usize], uses: &[usize], keep: &mut [bool]) {
    let Op::Set { d, s: K(0) } = ops[i] else {
        return;
    };
    if uses.get(d as usize) != Some(&1) {
        return;
    }
    let mut end = i + 1;
    while end < ops.len()
        && end - i <= 12
        && incoming[end] == 0
        && matches!(ops[end], Op::Branch { .. })
    {
        end += 1;
    }
    if end == i + 1
        || end + 1 >= ops.len()
        || !matches!(ops[end],Op::Set{d:r,s:K(1)} if r==d)
        || incoming[end] + incoming[end + 1] != end - i - 1
    {
        return;
    }
    let Op::Branch {
        op: Ne,
        ty: Ty::Bool,
        a: R(r),
        b: K(0),
        when,
        to,
    } = ops[end + 1]
    else {
        return;
    };
    if r != d
        || to as usize <= end + 1
        || !matches!(ops[end-1],Op::Branch{to,..} if to as usize==end+1)
        || !ops[i + 1..end]
            .iter()
            .all(|o| matches!(o,Op::Branch{to,..} if *to as usize==end || *to as usize==end+1))
    {
        return;
    }
    for (at, o) in ops[i + 1..end].iter_mut().enumerate() {
        let Op::Branch {
            to: t, when: sense, ..
        } = o
        else {
            unreachable!()
        };
        if i + 2 + at == end {
            *sense ^= when;
            *t = to;
        } else {
            *t = if (*t as usize == end) == when {
                to
            } else {
                end as u32 + 2
            };
        }
        incoming[*t as usize] += 1;
    }
    keep[i] = false;
    keep[end..=end + 1].fill(false);
}

// A chain of early Boolean returns feeding one test. Each jump into
// the test must come from the chain, so the result is never live after it.
fn returns(
    ops: &mut [Op],
    i: usize,
    incoming: &mut [usize],
    uses: &[usize],
    keep: &mut [bool],
) -> bool {
    let Op::Jump { to: end } = ops[i + 2] else {
        return false;
    };
    let end = end as usize;
    let Op::Branch {
        op: Ne,
        ty: Ty::Bool,
        a: R(d),
        b: K(0),
        when,
        to,
    } = ops[end]
    else {
        return false;
    };
    if end != i + 3 * incoming[end] + 1
        || to as usize <= end
        || uses.get(d as usize) != Some(&1)
        || !matches!(ops[end-1],Op::Set{d:r,s:K(0|1)} if r==d)
    {
        return false;
    }
    for k in (i..end - 1).step_by(3) {
        if incoming[k + 1..=k + 3] != [0, 0, 1]
            || !matches!(ops[k],Op::Branch{to,..} if to as usize==k+3)
            || !matches!(ops[k+1],Op::Set{d:r,s:K(0|1)} if r==d)
            || !matches!(ops[k+2],Op::Jump{to} if to as usize==end)
        {
            return false;
        }
    }
    let dest = |v| if (v == 1) == when { to } else { end as u32 + 1 };
    for k in (i..end - 1).step_by(3) {
        let Op::Set { s: K(v), .. } = ops[k + 1] else {
            unreachable!()
        };
        let Op::Branch { when, to, .. } = &mut ops[k] else {
            unreachable!()
        };
        *when = !*when;
        *to = dest(v);
        incoming[*to as usize] += 1;
        keep[k + 1..=k + 2].fill(false);
    }
    let Op::Set { s: K(v), .. } = ops[end - 1] else {
        unreachable!()
    };
    keep[end - 1] = false;
    if dest(v) == to {
        ops[end] = Op::Jump { to };
    } else {
        keep[end] = false;
    }
    true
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
        if keep[i] && matches!(ops[i], Op::Set { .. }) {
            condition(ops, i, &mut incoming, uses, &mut keep);
        }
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
        if t == i + 3 && returns(ops, i, &mut incoming, uses, &mut keep) {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn early_returns_branch_to_the_callers_two_exits() {
        let cmp = |to| Op::Branch {
            op: Eq,
            ty: U64,
            a: R(0),
            b: K(to as u64),
            when: false,
            to,
        };
        let value = |v| Op::Set { d: 1, s: K(v) };
        for when in [false, true] {
            let mut ops = vec![
                cmp(3),
                value(1),
                Op::Jump { to: 7 },
                cmp(6),
                value(0),
                Op::Jump { to: 7 },
                value(1),
                Op::Branch {
                    op: Ne,
                    ty: Ty::Bool,
                    a: R(1),
                    b: K(0),
                    when,
                    to: 9,
                },
                Op::Exit { v: K(0) },
                Op::Exit { v: K(1) },
            ];
            let mut shared = ops.clone();
            shared.push(cmp(7));
            select(&mut shared, &mut vec![U64, Ty::Bool], &[false; 11], &[3, 1]);
            assert!(matches!(shared[1], Op::Set { .. }));
            select(&mut ops, &mut vec![U64, Ty::Bool], &[false; 10], &[2, 1]);
            let fall = if when { 3 } else { 2 };
            assert!(matches!(ops[0], Op::Branch { when:true, to, .. } if to==fall+u32::from(when)));
            assert!(
                matches!(ops[1], Op::Branch { when:true, to, .. } if to==fall+u32::from(!when))
            );
            assert!(matches!(ops[fall as usize], Op::Exit { v: K(0) }));
        }
    }

    #[test]
    fn inline_range_branches_without_a_boolean() {
        for when in [false, true] {
            let cmp = |op, b| Op::Branch {
                op,
                ty: U64,
                a: R(0),
                b: K(b),
                when: false,
                to: 4,
            };
            let mut ops = vec![
                Op::Set { d: 1, s: K(0) },
                cmp(Ge, 11),
                cmp(Le, 42),
                Op::Set { d: 1, s: K(1) },
                Op::Branch {
                    op: Ne,
                    ty: Ty::Bool,
                    a: R(1),
                    b: K(0),
                    when,
                    to: 6,
                },
                Op::Exit { v: K(0) },
                Op::Exit { v: K(1) },
            ];
            select(&mut ops, &mut vec![U64, Ty::Bool], &[false; 7], &[2, 1]);
            assert_eq!(ops.len(), 4);
            assert!(matches!(ops[0],Op::Branch{to,..} if to==if when {2} else {3}));
            assert!(matches!(ops[1],Op::Branch{when:w,to:3,..} if w==when));
        }
    }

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
