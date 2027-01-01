use super::*;

// Replace a byte equality reduction with the existing vectorized host call.
// Leave the entry test and the first guard in place. After that guard the
// length is positive, and each subsequent access is proven by the back edge.
pub(super) fn count(m: &mut Module) {
    let mut uses = vec![0; m.regs.len()];
    for f in &mut m.funcs {
        let ops = &mut f.ops;
        let mut incoming = vec![0; ops.len()];
        for op in &mut *ops {
            if let Some(t) = target(op) {
                incoming[*t as usize] += 1;
            }
            inputs(op, |s| {
                if let R(r) = s {
                    uses[*r as usize] += 1;
                }
            });
        }
        let mut keep = vec![true; ops.len()];
        for end in 10..ops.len() {
            let Op::Branch {
                op: Bin::Lt,
                ty: U64,
                a: R(i),
                b: len,
                when: true,
                to,
            } = ops[end]
            else {
                continue;
            };
            let top = to as usize;
            if top + 7 != end
                || incoming[top] != 1
                || incoming[top - 2..top]
                    .iter()
                    .chain(&incoming[top + 1..=end])
                    .any(|&v| v != 0)
            {
                continue;
            }
            let [
                Op::Set { d: acc, s: K(0) },
                Op::Set { d: index, s: K(0) },
                Op::Branch {
                    when: false,
                    to: exit,
                    ..
                },
                Op::Guard {
                    op: Bin::Lt,
                    ty: U64,
                    a: x,
                    b: y,
                    ..
                },
                Op::Load {
                    ty: Ty::U(8),
                    d: byte,
                    base,
                    i: at,
                },
                Op::Bin {
                    op: Bin::Eq,
                    ty: Ty::U(8),
                    d: flag,
                    a: value,
                    b: K(key),
                },
                Op::Cast {
                    from: Ty::Bool,
                    to: U64,
                    d: wide,
                    a: bit,
                },
                Op::Bin {
                    op: Bin::Add,
                    ty: U64,
                    d: next,
                    a: sum,
                    b: add,
                },
                Op::Set { d: dest, s: update },
                Op::Bin {
                    op: Bin::Add,
                    ty: U64,
                    d: step,
                    a: prev,
                    b: K(1),
                },
            ] = &ops[top - 3..end]
            else {
                continue;
            };
            let names = [i, *acc, *byte, *flag, *wide, *next];
            if *index != i
                || *exit as usize != end + 1
                || *x != R(i)
                || *y != len
                || *at != R(i)
                || *value != R(*byte)
                || *bit != R(*flag)
                || *sum != R(*acc)
                || *add != R(*wide)
                || *dest != *acc
                || *update != R(*next)
                || *step != i
                || *prev != R(i)
                || names
                    .iter()
                    .enumerate()
                    .any(|(j, r)| names[..j].contains(r) || R(*r) == len || R(*r) == *base)
                || names[2..].iter().any(|r| uses[*r as usize] != 1)
                || uses[i as usize] != 4
            {
                continue;
            }
            ops[top + 1] = Op::Host {
                h: Host::Count8,
                args: Box::new([*base, len, K(*key)]),
                d: Box::new([*acc]),
            };
            keep[top + 2..=end].fill(false);
        }
        simplify::compact(ops, &keep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_reduce_the_checked_range() {
        let mut m = Module {
            regs: vec![U64, U64, U64, U64, Ty::U(8), Ty::Bool, U64, U64],
            funcs: vec![Func {
                params: vec![0, 1],
                ops: vec![
                    Op::Set { d: 2, s: K(0) },
                    Op::Set { d: 3, s: K(0) },
                    Op::Branch {
                        op: Bin::Lt,
                        ty: U64,
                        a: K(0),
                        b: R(1),
                        when: false,
                        to: 11,
                    },
                    Op::Guard {
                        op: Bin::Lt,
                        ty: U64,
                        a: R(3),
                        b: R(1),
                        trap: 8,
                    },
                    Op::Load {
                        ty: Ty::U(8),
                        d: 4,
                        base: R(0),
                        i: R(3),
                    },
                    Op::Bin {
                        op: Bin::Eq,
                        ty: Ty::U(8),
                        d: 5,
                        a: R(4),
                        b: K(37),
                    },
                    Op::Cast {
                        from: Ty::Bool,
                        to: U64,
                        d: 6,
                        a: R(5),
                    },
                    Op::Bin {
                        op: Bin::Add,
                        ty: U64,
                        d: 7,
                        a: R(2),
                        b: R(6),
                    },
                    Op::Set { d: 2, s: R(7) },
                    Op::Bin {
                        op: Bin::Add,
                        ty: U64,
                        d: 3,
                        a: R(3),
                        b: K(1),
                    },
                    Op::Branch {
                        op: Bin::Lt,
                        ty: U64,
                        a: R(3),
                        b: R(1),
                        when: true,
                        to: 3,
                    },
                    Op::Exit { v: R(2) },
                ],
                ..Func::default()
            }],
            ..Module::default()
        };
        let mut short = m.clone();
        if let Op::Guard { b, .. } = &mut short.funcs[0].ops[3] {
            *b = K(10);
        }
        count(&mut short);
        assert!(matches!(short.funcs[0].ops[4], Op::Load { .. }));
        count(&mut m);
        assert!(matches!(m.funcs[0].ops[3], Op::Guard { trap: 8, .. }));
        assert!(matches!(
            m.funcs[0].ops[4],
            Op::Host {
                h: Host::Count8,
                ..
            }
        ));
        assert_eq!(m.funcs[0].ops.len(), 6);
    }
}
