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
    promote(m);
}

struct Slot {
    ty: Ty,
    idx: u64,
    start: u64,
    end: u64,
    reg: Reg,
    load: bool,
    store: bool,
    uses: u32,
}

// Promote disjoint constant-offset slots of one invariant base across a
// branchless, trap-free inner loop so repeated updates stay in registers.
fn promote(m: &mut Module) {
    let mut reg_map = Vec::new();
    for f in &mut m.funcs {
        let ops = &mut f.ops;
        let mut incoming = vec![0u32; ops.len()];
        for op in &mut *ops {
            if let Some(t) = target(op) {
                incoming[*t as usize] += 1;
            }
        }
        let mut plans = Vec::new();
        let mut until = 0usize;
        for end in 0..ops.len() {
            let Op::Branch { to, .. } = ops[end] else {
                continue;
            };
            let top = to as usize;
            if top < until
                || top >= end
                || end - top > 512
                || end + 1 >= ops.len()
                || incoming[top] != 1
                || incoming[top + 1..=end].iter().any(|&v| v != 0)
            {
                continue;
            }
            let mut base: Option<Reg> = None;
            let mut slots: Vec<Slot> = Vec::new();
            let mut edits: Vec<(usize, usize, bool, Op)> = Vec::new();
            let mut ok = true;
            for (i, op) in ops[top..end].iter().enumerate() {
                if matches!(
                    op,
                    Op::Branch { .. }
                        | Op::Jump { .. }
                        | Op::Ret { .. }
                        | Op::Exit { .. }
                        | Op::Trap { .. }
                        | Op::Guard { .. }
                        | Op::Call { .. }
                        | Op::Host { .. }
                ) {
                    ok = false;
                    break;
                }
                let (is_load, ty, b, idx, val) = match *op {
                    Op::Load {
                        ty,
                        d,
                        base: R(b),
                        i: K(idx),
                    } => (true, ty, b, idx, R(d)),
                    Op::Store {
                        ty,
                        base: R(b),
                        i: K(idx),
                        v,
                    } => (false, ty, b, idx, v),
                    Op::Load { .. } | Op::Store { .. } => {
                        ok = false;
                        break;
                    }
                    _ => continue,
                };
                if let Some(prev) = base {
                    if prev != b {
                        ok = false;
                        break;
                    }
                } else {
                    base = Some(b);
                }
                if !is_load {
                    let canonical = match val {
                        R(r) => m.regs[r as usize] == ty,
                        K(c) => match ty {
                            Ty::U(_) | Ty::I(_) => cast(Ty::U(64), ty, c) == c,
                            Ty::Bool => c <= 1,
                            Ty::F(64) => true,
                            Ty::F(32) => c <= u32::MAX as u64,
                            _ => false,
                        },
                    };
                    if !canonical {
                        ok = false;
                        break;
                    }
                }
                let Some(start) = idx.checked_mul(size(ty)) else {
                    ok = false;
                    break;
                };
                let Some(finish) = start.checked_add(size(ty)) else {
                    ok = false;
                    break;
                };
                let slot_i = if let Some(pos) =
                    slots.iter().position(|s| s.start < finish && start < s.end)
                {
                    if slots[pos].ty != ty || slots[pos].idx != idx {
                        ok = false;
                        break;
                    }
                    pos
                } else {
                    if slots.len() >= 32 {
                        ok = false;
                        break;
                    }
                    let pos = slots.len();
                    slots.push(Slot {
                        ty,
                        idx,
                        start,
                        end: finish,
                        reg: pos as Reg,
                        load: is_load,
                        store: !is_load,
                        uses: 0,
                    });
                    pos
                };
                slots[slot_i].uses += 1;
                if !is_load {
                    slots[slot_i].store = true;
                }
                edits.push((
                    top + i,
                    slot_i,
                    is_load,
                    if is_load {
                        let R(d) = val else { unreachable!() };
                        Op::Set { d, s: K(0) }
                    } else {
                        Op::Set { d: 0, s: val }
                    },
                ));
            }
            let Some(b) = base else {
                continue;
            };
            if !ok || slots.is_empty() || !slots.iter().any(|s| s.store) {
                continue;
            }
            if ops[top..=end].iter_mut().any(|o| outputs(o).contains(&b)) {
                continue;
            }
            // Cap promoted slots so they stay in hardware GPRs instead of spilling.
            let mut order: Vec<usize> = (0..slots.len())
                .filter(|&i| slots[i].store && slots[i].uses >= 2)
                .collect();
            order.sort_by_key(|&i| (std::cmp::Reverse(slots[i].uses), slots[i].start));
            order.truncate(6);
            if order.is_empty() {
                continue;
            }
            reg_map.clear();
            reg_map.resize(slots.len(), u32::MAX);
            for &i in &order {
                let r = m.regs.len() as Reg;
                m.regs.push(slots[i].ty);
                reg_map[i] = r;
                slots[i].reg = r;
            }
            let mut kept_edits: Vec<(usize, Op)> = Vec::new();
            for (at, slot_i, is_load, mut op) in edits {
                let r = reg_map[slot_i];
                if r == u32::MAX {
                    continue;
                }
                if let Op::Set { d, s } = &mut op {
                    if is_load {
                        *s = R(r);
                    } else {
                        *d = r;
                    }
                }
                kept_edits.push((at, op));
            }
            let mut pre = Vec::new();
            let mut post = Vec::new();
            for &i in &order {
                let s = &slots[i];
                if s.load {
                    pre.push(Op::Load {
                        ty: s.ty,
                        d: s.reg,
                        base: R(b),
                        i: K(s.idx),
                    });
                }
                if s.store {
                    post.push(Op::Store {
                        ty: s.ty,
                        base: R(b),
                        i: K(s.idx),
                        v: R(s.reg),
                    });
                }
            }
            plans.push((top, end, pre, post, kept_edits));
            until = end + 2;
        }
        if plans.is_empty() {
            continue;
        }
        let mut new_ops = Vec::with_capacity(ops.len() + 32);
        let mut offsets = vec![0u32; ops.len()];
        let mut it = plans.into_iter().peekable();
        let mut i = 0;
        while i < ops.len() {
            if let Some(&(top, _, _, _, _)) = it.peek()
                && i == top
            {
                let (top, end, pre, post, edits) = it.next().unwrap();
                new_ops.extend(pre);
                let mut e = edits.into_iter().peekable();
                for k in top..=end {
                    offsets[k] = new_ops.len() as u32;
                    if let Some((_, rep)) = e.next_if(|&(at, _)| at == k) {
                        new_ops.push(rep);
                    } else {
                        new_ops.push(ops[k].clone());
                    }
                }
                new_ops.extend(post);
                i = end + 1;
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

    #[test]
    fn promote_constant_slots_across_loop() {
        let mut m = Module {
            regs: vec![U64, U64, Ty::U(32)],
            funcs: vec![Func {
                params: vec![0, 1],
                ops: vec![
                    Op::Branch {
                        op: Bin::Lt,
                        ty: U64,
                        a: R(1),
                        b: K(10),
                        when: false,
                        to: 6,
                    },
                    Op::Load {
                        ty: Ty::U(32),
                        d: 2,
                        base: R(0),
                        i: K(0),
                    },
                    Op::Bin {
                        op: Bin::Add,
                        ty: Ty::U(32),
                        d: 2,
                        a: R(2),
                        b: K(1),
                    },
                    Op::Store {
                        ty: Ty::U(32),
                        base: R(0),
                        i: K(0),
                        v: R(2),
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
                        b: K(10),
                        when: true,
                        to: 1,
                    },
                    Op::Exit { v: K(0) },
                ],
                ..Func::default()
            }],
            ..Module::default()
        };
        promote(&mut m);
        let ops = &m.funcs[0].ops;
        assert!(matches!(ops[0], Op::Branch { to: 8, .. }));
        assert!(matches!(ops[1], Op::Load { d: 3, .. }));
        assert!(matches!(ops[2], Op::Set { d: 2, s: R(3) }));
        assert!(matches!(ops[4], Op::Set { d: 3, s: R(2) }));
        assert!(matches!(ops[6], Op::Branch { to: 2, .. }));
        assert!(matches!(ops[7], Op::Store { v: R(3), .. }));
        assert!(matches!(ops[8], Op::Exit { .. }));
    }
}
