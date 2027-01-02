use super::*;
use Bin::*;

// The builder may test the value just copied to a loop variable.
fn less(ops: &[Op], edges: &[Option<usize>], at: usize, when: bool, r: Reg, limit: Src) -> bool {
    let Op::Branch {
        op: Lt,
        ty: U64,
        a,
        b,
        when: sense,
        ..
    } = ops[at]
    else {
        return false;
    };
    // Inlining can leave a private copy of the slice length as well.
    let same = |v: Src, copy: Src| {
        if v == copy {
            return true;
        }
        for i in (at.saturating_sub(12)..at).rev() {
            if edges[i + 1].is_some() {
                break;
            }
            match ops[i] {
                Op::Set { d, s } if R(d) == copy && s == v => return true,
                Op::Set { d, .. }
                | Op::Load { d, .. }
                | Op::Bin { d, .. }
                | Op::Un { d, .. }
                | Op::Cast { d, .. }
                    if R(d) != v && R(d) != copy => {}
                Op::Guard { .. } => {}
                _ => break,
            }
        }
        false
    };
    sense == when && same(a, R(r)) && same(b, limit)
}

// At a join, follow copies back to a checked value or a constant on every
// incoming path. A cycle without a proof simply exhausts the search budget.
fn checked(ops: &mut [Op], incoming: &[(usize, usize)], at: usize, r: Reg, k: u64) -> bool {
    let mut pending = [(0, 0); 64];
    pending[0] = (at, r);
    let mut n = 1;
    for _ in 0..64 {
        if n == 0 {
            return true;
        }
        n -= 1;
        let (i, r) = pending[n];
        if i == 0 {
            return false;
        }
        let mut p = incoming[i].0;
        while p != usize::MAX {
            if n + 1 == pending.len() {
                return false;
            }
            // Jumps and branches don't write registers.
            pending[n] = (p, r);
            n += 1;
            p = incoming[p].1;
        }
        let op = &mut ops[i - 1];
        let src = match *op {
            Op::Jump { .. } | Op::Ret { .. } | Op::Trap { .. } | Op::Exit { .. } => continue,
            Op::Guard {
                op: Lt,
                ty: U64,
                a: R(a),
                b: K(b),
                ..
            } if a == r && b <= k => continue,
            Op::Set { d, s: K(c) } if d == r && c < k => continue,
            Op::Set { d, s: R(s) } if d == r => s,
            _ => {
                if outputs(op).contains(&r) {
                    return false;
                }
                r
            }
        };
        pending[n] = (i - 1, src);
        n += 1;
    }
    false
}

// Unsigned upper bounds. A join with an unknown forward edge forgets
// everything. At a loop header keep only facts that survive every back edge.
pub(super) fn bounds(m: &mut Module) {
    let mut high = vec![(0, u64::MAX); m.regs.len()];
    let mut room = vec![(0, 0); m.regs.len()];
    let mut nz = vec![0usize; m.regs.len()];
    let mut uses = vec![0; m.regs.len()];
    let mut epoch = 0usize;
    for f in &mut m.funcs {
        epoch += 1;
        let ops = &mut f.ops;
        let mut edges = vec![None; ops.len()];
        let mut incoming = vec![(usize::MAX, usize::MAX); ops.len()];
        let mut budget = 4 * ops.len();
        let mut safe = vec![false; ops.len()];
        for (i, op) in ops.iter_mut().enumerate() {
            inputs(op, |s| {
                if let R(r) = s {
                    uses[*r as usize] += 1;
                }
            });
            if let Some(t) = target(op) {
                let t = *t as usize;
                incoming[i].1 = incoming[t].0;
                incoming[t].0 = i;
                edges[t] = Some(if t < i && edges[t].is_none() && i - t < budget {
                    budget -= i - t + 1;
                    i
                } else {
                    usize::MAX
                });
            }
        }
        let mut keep = vec![true; ops.len()];
        for (i, edge) in edges.iter().copied().enumerate() {
            if let Some(end) = edge {
                if end == usize::MAX {
                    epoch += 1;
                } else {
                    if let Op::Guard {
                        op: Lt,
                        ty: U64,
                        a: R(r),
                        b,
                        ..
                    } = ops[i]
                        && i > 0
                        && less(ops, &edges, i - 1, false, r, b)
                        && less(ops, &edges, end, true, r, b)
                    {
                        keep[i] = false;
                    }
                    let limit = match ops[end] {
                        Op::Branch {
                            op: Lt,
                            ty: U64,
                            a: R(r),
                            b: K(k),
                            when: true,
                            ..
                        } if k != 0 => Some((r, upper(&high, epoch, R(r)).max(k - 1))),
                        _ => None,
                    };
                    for op in &mut ops[i..=end] {
                        for r in outputs(op) {
                            high[*r as usize].0 = 0;
                            room[*r as usize].0 = 0;
                            nz[*r as usize] = 0;
                        }
                    }
                    if let Some((r, hi)) = limit {
                        high[r as usize] = (epoch, hi);
                    }
                }
            }
            let op = &mut ops[i];
            let get = |s| upper(&high, epoch, s);
            if let Op::Cast { from, to, a, .. } = op
                && *from == U64
                && to.float()
                && get(*a) < (1u64 << 63)
            {
                *from = Ty::I(64);
            }
            let available = match *op {
                Op::Addr { at, data, .. } => {
                    let n = if data {
                        m.data.len()
                    } else {
                        m.storage as usize
                    };
                    (epoch, n.saturating_sub(at as usize) as u64)
                }
                Op::Set { s: R(r), .. } => room[r as usize],
                Op::Load {
                    ty,
                    base: R(r),
                    i: index,
                    ..
                } => {
                    let (time, bytes) = room[r as usize];
                    safe[i] = time == epoch && get(index) < bytes / size(ty);
                    (0, 0)
                }
                _ => (0, 0),
            };
            let nonzero = match *op {
                Op::Set { s: K(k), .. } => k != 0,
                Op::Set { s: R(r), .. } => nz[r as usize] == epoch,
                _ => false,
            };
            let max = match *op {
                Op::Set { s, .. } => get(s),
                Op::Cast {
                    from: Ty::U(n),
                    to: Ty::U(_),
                    a,
                    ..
                } => get(a).min(u64::MAX >> (64 - n)),
                Op::Bin { op, ty, a, b, .. } if !ty.float() => {
                    let (x, y) = (get(a), get(b));
                    match op {
                        _ if op.compares() => 1,
                        _ if !matches!(ty, Ty::U(_)) => u64::MAX,
                        And | Min => x.min(y),
                        Max => x.max(y),
                        Add => x.saturating_add(y),
                        Mul => x.saturating_mul(y),
                        Rem => y.saturating_sub(1),
                        Sub if let K(v) = a
                            && y <= v =>
                        {
                            v
                        }
                        Shr if let K(v) = b => x >> (v & 63),
                        _ => u64::MAX,
                    }
                }
                Op::Guard {
                    op: cmp,
                    ty: U64,
                    a,
                    b,
                    ..
                }
                | Op::Branch {
                    op: cmp,
                    ty: U64,
                    a,
                    b,
                    ..
                } => {
                    let known = match (a, b) {
                        (_, K(k)) if get(a) < k => Some(bin(cmp, U64, 0, 1) != 0),
                        (K(k), _) if get(b) < k => Some(bin(cmp, U64, 1, 0) != 0),
                        _ if a == b => Some(bin(cmp, U64, 0, 0) != 0),
                        _ => None,
                    };
                    let when = matches!(op, Op::Branch { when: true, .. });
                    if let Some(value) = known {
                        match *op {
                            Op::Branch { to, .. } if value == when => *op = Op::Jump { to },
                            Op::Guard { trap, .. } if !value => *op = Op::Trap { trap },
                            _ => keep[i] = false,
                        }
                    } else if matches!(
                        *op,
                        Op::Guard {
                            op: Ne,
                            a: R(_),
                            b: K(0),
                            ..
                        }
                    ) && let Op::Guard { a: R(r), .. } = *op
                    {
                        if nz[r as usize] == epoch {
                            keep[i] = false;
                        } else {
                            nz[r as usize] = epoch;
                        }
                    } else if let R(r) = a {
                        let hi = match (cmp, when) {
                            (Lt, false) | (Ge, true) => get(b).saturating_sub(1),
                            (Le, false) | (Gt, true) | (Eq, false) | (Ne, true) => get(b),
                            _ => u64::MAX,
                        };
                        high[r as usize] = (epoch, get(a).min(hi));
                    }
                    continue;
                }
                _ => u64::MAX,
            };
            for &mut r in outputs(op) {
                let cap = match m.regs[r as usize] {
                    Ty::U(n) => u64::MAX >> (64 - n),
                    Ty::Bool => 1,
                    _ => u64::MAX,
                };
                high[r as usize] = (epoch, max.min(cap));
                room[r as usize] = available;
                nz[r as usize] = if nonzero { epoch } else { 0 };
            }
        }
        for i in 0..ops.len() {
            if keep[i]
                && let Op::Guard {
                    op: Lt,
                    ty: U64,
                    a: R(r),
                    b: K(k),
                    ..
                } = ops[i]
                && checked(ops, &incoming, i, r, k)
            {
                keep[i] = false;
            }
        }
        super::simplify::compact(ops, &keep);
        let mut k = 0;
        safe.retain(|_| {
            k += 1;
            keep[k - 1]
        });
        select::select(ops, &mut m.regs, &safe, &uses);
    }
}

fn upper(high: &[(usize, u64)], epoch: usize, s: Src) -> u64 {
    match s {
        K(k) => k,
        R(r) if high[r as usize].0 == epoch => high[r as usize].1,
        _ => u64::MAX,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checked_indices_survive_a_join_only_on_every_path() {
        let guard = |r, k, trap| Op::Guard {
            op: Lt,
            ty: U64,
            a: R(r),
            b: K(k),
            trap,
        };
        for (initial, bound, needed) in [(0, 8, false), (8, 8, true), (0, 9, true)] {
            let mut m = Module {
                regs: vec![U64; 2],
                funcs: vec![Func {
                    params: vec![0],
                    ops: vec![
                        Op::Set {
                            d: 1,
                            s: K(initial),
                        },
                        Op::Branch {
                            op: Eq,
                            ty: U64,
                            a: R(0),
                            b: K(42),
                            when: true,
                            to: 4,
                        },
                        guard(0, bound, 0),
                        Op::Set { d: 1, s: R(0) },
                        guard(1, 8, 1),
                        Op::Exit { v: R(1) },
                    ],
                    ..Func::default()
                }],
                ..Module::default()
            };
            bounds(&mut m);
            assert_eq!(
                m.funcs[0]
                    .ops
                    .iter()
                    .any(|op| matches!(op, Op::Guard { trap: 1, .. })),
                needed
            );
            assert!(
                m.funcs[0]
                    .ops
                    .iter()
                    .any(|op| matches!(op, Op::Guard { trap: 0, .. }))
            );
        }
    }

    #[test]
    fn a_loop_must_check_the_first_iteration_and_every_new_index() {
        let guard = |trap| Op::Guard {
            op: Lt,
            ty: U64,
            a: R(0),
            b: K(8),
            trap,
        };
        for checked_update in [true, false] {
            let mut m = Module {
                regs: vec![U64; 2],
                funcs: vec![Func {
                    params: vec![0, 1],
                    ops: vec![
                        guard(0),
                        Op::Branch {
                            op: Eq,
                            ty: U64,
                            a: R(0),
                            b: K(0),
                            when: true,
                            to: 6,
                        },
                        Op::Set { d: 0, s: R(1) },
                        if checked_update {
                            guard(1)
                        } else {
                            Op::Set { d: 1, s: K(9) }
                        },
                        Op::Branch {
                            op: Ne,
                            ty: U64,
                            a: R(0),
                            b: K(2),
                            when: true,
                            to: 1,
                        },
                        Op::Jump { to: 6 },
                        guard(2),
                        Op::Exit { v: R(0) },
                    ],
                    ..Func::default()
                }],
                ..Module::default()
            };
            bounds(&mut m);
            let traps: Vec<_> = m.funcs[0]
                .ops
                .iter()
                .filter_map(|op| match op {
                    Op::Guard { trap, .. } => Some(*trap),
                    _ => None,
                })
                .collect();
            assert_eq!(traps, if checked_update { [0, 1] } else { [0, 2] });
        }
    }

    #[test]
    fn copied_limit_must_still_equal_the_tested_length() {
        let ops = [
            Op::Set { d: 2, s: R(0) },
            Op::Set { d: 1, s: K(0) },
            Op::Branch {
                op: Lt,
                ty: U64,
                a: K(0),
                b: R(0),
                when: false,
                to: 4,
            },
        ];
        assert!(less(&ops, &[None; 3], 2, false, 1, R(2)));
        assert!(!less(&ops, &[None, Some(3), None], 2, false, 1, R(2)));
        let changed = [
            ops[0].clone(),
            Op::Set { d: 0, s: K(8) },
            ops[1].clone(),
            ops[2].clone(),
        ];
        assert!(!less(&changed, &[None; 4], 3, false, 1, R(2)));
    }

    #[test]
    fn loop_bound_and_mask_preserve_first_possible_trap() {
        let guard = |b, trap| Op::Guard {
            op: Lt,
            ty: U64,
            a: R(2),
            b: K(b),
            trap,
        };
        let mut m = Module {
            regs: vec![U64; 3],
            funcs: vec![Func {
                params: vec![0],
                ops: vec![
                    Op::Set { d: 1, s: K(0) },
                    Op::Bin {
                        op: And,
                        ty: U64,
                        d: 2,
                        a: R(0),
                        b: K(511),
                    },
                    Op::Bin {
                        op: Add,
                        ty: U64,
                        d: 2,
                        a: R(1),
                        b: R(2),
                    },
                    guard(1023, 1),
                    guard(1022, 2),
                    guard(1022, 3),
                    Op::Bin {
                        op: Add,
                        ty: U64,
                        d: 1,
                        a: R(1),
                        b: K(1),
                    },
                    Op::Branch {
                        op: Lt,
                        ty: U64,
                        a: R(1),
                        b: K(512),
                        when: true,
                        to: 1,
                    },
                    Op::Exit { v: K(0) },
                ],
                ..Func::default()
            }],
            ..Module::default()
        };
        bounds(&mut m);
        assert_eq!(m.funcs[0].ops.len(), 7);
        assert!(matches!(m.funcs[0].ops[3], Op::Guard { trap: 2, .. }));
    }

    #[test]
    fn narrow_u64_to_float_cast_drops_sign_branch() {
        let mut m = Module {
            regs: vec![U64, Ty::F(64), U64],
            funcs: vec![Func {
                params: vec![0],
                ops: vec![
                    Op::Bin {
                        op: And,
                        ty: U64,
                        d: 2,
                        a: R(0),
                        b: K(65535),
                    },
                    Op::Cast {
                        from: U64,
                        to: Ty::F(64),
                        d: 1,
                        a: R(2),
                    },
                    Op::Cast {
                        from: U64,
                        to: Ty::F(64),
                        d: 1,
                        a: R(0),
                    },
                    Op::Ret {
                        v: Box::new([R(1)]),
                    },
                ],
                ..Func::default()
            }],
            ..Module::default()
        };
        bounds(&mut m);
        assert!(matches!(
            m.funcs[0].ops[1],
            Op::Cast {
                from: Ty::I(64),
                to: Ty::F(64),
                ..
            }
        ));
        assert!(matches!(
            m.funcs[0].ops[2],
            Op::Cast {
                from: Ty::U(64),
                to: Ty::F(64),
                ..
            }
        ));
    }

    #[test]
    fn drops_redundant_nonzero_guard_in_invariant_loop() {
        let guard = |trap| Op::Guard {
            op: Ne,
            ty: U64,
            a: R(0),
            b: K(0),
            trap,
        };
        let mut m = Module {
            regs: vec![U64; 2],
            funcs: vec![Func {
                params: vec![0, 1],
                ops: vec![
                    guard(1),
                    Op::Bin {
                        op: Bin::Sub,
                        ty: U64,
                        d: 1,
                        a: R(1),
                        b: K(1),
                    },
                    guard(2),
                    Op::Branch {
                        op: Bin::Ne,
                        ty: U64,
                        a: R(1),
                        b: K(0),
                        when: true,
                        to: 1,
                    },
                    Op::Exit { v: R(1) },
                ],
                ..Func::default()
            }],
            ..Module::default()
        };
        bounds(&mut m);
        assert_eq!(
            m.funcs[0]
                .ops
                .iter()
                .filter(|o| matches!(o, Op::Guard { .. }))
                .count(),
            1
        );
    }
}
