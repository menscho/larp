use super::*;

// Hoist from the straight prefix of single-entry inner loops. Limit both
// the number of new live ranges and the amount of code inspected per loop.
pub(super) fn loops(m: &mut Module) {
    // Unroll before hoisting so the counter initializer still precedes the header.
    unroll(m);
    let n = m.regs.len();
    let mut defs = vec![0; n];
    let mut varying = vec![false; n];
    let mut first = vec![usize::MAX; n];
    let mut sum = vec![None; n];
    for f in &mut m.funcs {
        let ops = &mut f.ops;
        let mut incoming = vec![0; ops.len()];
        for &p in &f.params {
            defs[p as usize] += 1;
        }
        for (i, op) in ops.iter_mut().enumerate() {
            inputs(op, |s| {
                if let R(r) = s {
                    first[*r as usize] = first[*r as usize].min(i);
                }
            });
            if let Some(t) = target(op) {
                incoming[*t as usize] += 1;
            }
            for &mut d in outputs(op) {
                defs[d as usize] += 1;
            }
        }
        let mut skip = vec![false; ops.len()];
        let mut pre = Vec::new();
        let mut until = 0;
        for end in 0..ops.len() {
            let Op::Branch { to, .. } = ops[end] else {
                continue;
            };
            let top = to as usize;
            if top < until || top >= end || end - top > 128 || incoming[top] != 1 {
                continue;
            }
            if incoming[top + 1..=end].iter().any(|&v| v != 0) {
                continue;
            }
            until = end + 1;
            for op in &mut ops[top..=end] {
                for &mut r in outputs(op) {
                    varying[r as usize] = true;
                    sum[r as usize] = None;
                }
            }
            let mut rows = Vec::new();
            let mut before = Vec::new();
            for i in top..end {
                if before.len() >= 8 {
                    break;
                }
                let fixed = |s: Src| !matches!(s,R(r) if varying[r as usize]);
                match ops[i] {
                    Op::Bin { op, ty, d, a, b }
                        if !ty.float()
                            && !matches!(op, Bin::Div | Bin::Rem)
                            && defs[d as usize] == 1
                            && first[d as usize] > i =>
                    {
                        if fixed(a) && fixed(b) {
                            before.push(ops[i].clone());
                            skip[i] = true;
                            varying[d as usize] = false;
                        } else if op == Bin::Add && ty == U64 && fixed(a) != fixed(b) {
                            sum[d as usize] = Some(if fixed(a) { (i, a, b) } else { (i, b, a) });
                        }
                    }
                    Op::Load {
                        base, i: R(r), ty, ..
                    }
                    | Op::Store {
                        base, i: R(r), ty, ..
                    } if fixed(base) => {
                        // base + (row + column) * width, modulo 2^64.
                        let Some((at, row, col)) = sum[r as usize] else {
                            continue;
                        };
                        if let R(c) = col
                            && ops[at + 1..i].iter_mut().any(|o| outputs(o).contains(&c))
                        {
                            continue;
                        }
                        if !varying[r as usize] || !fixed(row) {
                            continue;
                        }
                        let key = (base, row, size(ty));
                        let addr = if let Some(&(_, addr)) = rows.iter().find(|(k, _)| *k == key) {
                            addr
                        } else {
                            let mut reg = || {
                                let d = m.regs.len() as Reg;
                                m.regs.push(U64);
                                d
                            };
                            let offset = if size(ty) == 1 {
                                row
                            } else {
                                let d = reg();
                                before.push(Op::Bin {
                                    op: Bin::Mul,
                                    ty: U64,
                                    d,
                                    a: row,
                                    b: K(size(ty)),
                                });
                                R(d)
                            };
                            let d = reg();
                            before.push(Op::Bin {
                                op: Bin::Add,
                                ty: U64,
                                d,
                                a: base,
                                b: offset,
                            });
                            rows.push((key, R(d)));
                            R(d)
                        };
                        if let Op::Load { base, i, .. } | Op::Store { base, i, .. } = &mut ops[i] {
                            *base = addr;
                            *i = col;
                        }
                    }
                    Op::Branch { .. }
                    | Op::Jump { .. }
                    | Op::Ret { .. }
                    | Op::Exit { .. }
                    | Op::Trap { .. } => break,
                    _ => {}
                }
            }
            for op in &mut ops[top..=end] {
                for &mut r in outputs(op) {
                    varying[r as usize] = false;
                    sum[r as usize] = None;
                }
            }
            if !before.is_empty() {
                pre.push((top, before));
            }
        }
        if pre.is_empty() {
            continue;
        }
        let mut pre = pre.into_iter().peekable();
        let mut offsets = Vec::new();
        for (i, op) in std::mem::take(ops).into_iter().enumerate() {
            if let Some((_, body)) = pre.next_if(|(top, _)| *top == i) {
                ops.extend(body);
            }
            offsets.push(ops.len() as u32);
            if !skip[i] {
                ops.push(op);
            }
        }
        for op in ops {
            if let Some(t) = target(op) {
                *t = offsets[*t as usize];
            }
        }
    }
}

// Unroll small constant single-entry inner loops so following simplify() can
// fold invariant address arithmetic and drop loop branches.
fn unroll(m: &mut Module) {
    let mut budget = 512usize;
    for f in &mut m.funcs {
        let ops = &mut f.ops;
        let mut incoming = vec![0u32; ops.len()];
        for op in &mut *ops {
            if let Some(t) = target(op) {
                incoming[*t as usize] += 1;
            }
        }
        let mut replacements: Vec<(usize, usize, Vec<Op>)> = Vec::new();
        let mut end = 0;
        while end < ops.len() {
            let Op::Branch {
                op: Bin::Lt,
                ty: U64,
                a: R(r),
                b: K(limit),
                when: true,
                to,
            } = ops[end]
            else {
                end += 1;
                continue;
            };
            let top = to as usize;
            let ok = top > 0
                && top + 2 <= end
                && incoming[top] == 1
                && incoming[top + 1..=end].iter().all(|&v| v == 0)
                && matches!(ops[top - 1], Op::Set { d, s: K(_) } if d == r)
                && matches!(
                    ops[end - 1],
                    Op::Bin {
                        op: Bin::Add,
                        ty: U64,
                        d,
                        a: R(x),
                        b: K(1),
                    } if d == r && x == r
                );
            if !ok {
                end += 1;
                continue;
            }
            let Op::Set { s: K(start), .. } = ops[top - 1] else {
                unreachable!()
            };
            let body_len = end - 1 - top;
            let Some(trip) = limit.checked_sub(start) else {
                end += 1;
                continue;
            };
            if !(2..=8).contains(&trip) || body_len > 24 || trip as usize * body_len > budget {
                end += 1;
                continue;
            }
            let simple = ops[top..end - 1].iter_mut().all(|op| {
                !matches!(
                    op,
                    Op::Branch { .. }
                        | Op::Jump { .. }
                        | Op::Ret { .. }
                        | Op::Exit { .. }
                        | Op::Trap { .. }
                        | Op::Call { .. }
                        | Op::Host { .. }
                ) && !outputs(op).contains(&r)
            });
            if !simple {
                end += 1;
                continue;
            }
            let mut out = Vec::with_capacity(trip as usize * (body_len + 1) + 1);
            for k in 0..trip {
                out.push(Op::Set {
                    d: r,
                    s: K(start + k),
                });
                out.extend_from_slice(&ops[top..end - 1]);
            }
            out.push(Op::Set { d: r, s: K(limit) });
            budget = budget.saturating_sub(out.len());
            replacements.push((top, end + 1, out));
            end += 1;
        }
        if replacements.is_empty() {
            continue;
        }
        let mut new_ops = Vec::with_capacity(ops.len() + 64);
        let mut offsets = vec![0u32; ops.len()];
        let mut it = replacements.into_iter().peekable();
        let mut i = 0;
        while i < ops.len() {
            if let Some(&(from, to, _)) = it.peek()
                && i == from
            {
                let (_, _, body) = it.next().unwrap();
                let base = new_ops.len() as u32;
                for slot in &mut offsets[from..to] {
                    *slot = base;
                }
                new_ops.extend(body);
                i = to;
            } else {
                offsets[i] = new_ops.len() as u32;
                new_ops.push(ops[i].clone());
                i += 1;
            }
        }
        for op in &mut new_ops {
            if let Some(t) = target(op) {
                *t = offsets[*t as usize];
            }
        }
        *ops = new_ops;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_in_preheader() {
        let mut m = Module {
            regs: vec![U64; 6],
            funcs: vec![Func {
                params: vec![0, 1, 2],
                ops: vec![
                    Op::Bin {
                        op: Bin::Mul,
                        ty: U64,
                        d: 3,
                        a: R(1),
                        b: K(50),
                    },
                    Op::Bin {
                        op: Bin::Add,
                        ty: U64,
                        d: 4,
                        a: R(3),
                        b: R(2),
                    },
                    Op::Load {
                        ty: U64,
                        d: 5,
                        base: R(0),
                        i: R(4),
                    },
                    Op::Bin {
                        op: Bin::Add,
                        ty: U64,
                        d: 2,
                        a: R(2),
                        b: K(1),
                    },
                    Op::Branch {
                        op: Bin::Lt,
                        ty: U64,
                        a: R(2),
                        b: K(50),
                        when: true,
                        to: 0,
                    },
                    Op::Exit { v: R(5) },
                ],
                ..Func::default()
            }],
            ..Module::default()
        };
        loops(&mut m);
        assert!(matches!(
            m.funcs[0].ops[4],
            Op::Load {
                base: R(7),
                i: R(2),
                ..
            }
        ));
        assert!(matches!(m.funcs[0].ops[6], Op::Branch { to: 3, .. }));
    }

    #[test]
    fn unroll_constant_inner_loop() {
        let mut m = Module {
            regs: vec![U64; 3],
            funcs: vec![Func {
                params: vec![0],
                ops: vec![
                    Op::Set { d: 1, s: K(0) },
                    Op::Load {
                        ty: U64,
                        d: 2,
                        base: R(0),
                        i: R(1),
                    },
                    Op::Bin {
                        op: Bin::Add,
                        ty: U64,
                        d: 1,
                        a: R(1),
                        b: K(1),
                    },
                    Op::Branch {
                        op: Bin::Lt,
                        ty: U64,
                        a: R(1),
                        b: K(3),
                        when: true,
                        to: 1,
                    },
                    Op::Exit { v: R(2) },
                ],
                ..Func::default()
            }],
            ..Module::default()
        };
        loops(&mut m);
        assert!(
            !m.funcs[0]
                .ops
                .iter()
                .any(|o| matches!(o, Op::Branch { .. }))
        );
        assert_eq!(
            m.funcs[0]
                .ops
                .iter()
                .filter(|o| matches!(o, Op::Load { .. }))
                .count(),
            3
        );
    }
}
