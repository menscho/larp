use super::*;

pub(super) fn simplify(m: &mut Module) {
    let n = m.regs.len();
    let mut defs = vec![0; n];
    let mut uses = vec![0; n];
    let mut written = vec![0; n];
    let mut copies = vec![None; n];
    for f in &mut m.funcs {
        let ops = &mut f.ops;
        let mut heads = vec![false; ops.len()];
        for &r in &f.params {
            defs[r as usize] += 1;
        }
        for op in &mut *ops {
            if let Some(t) = target(op) {
                heads[*t as usize] = true;
            }
            for &mut r in outputs(op) {
                defs[r as usize] += 1;
            }
        }
        let mut start = 1;
        let mut cache = reuse::Cache::default();
        let mut keep = vec![true; ops.len()];
        for (i, op) in ops.iter_mut().enumerate() {
            let pc = i + 1;
            if heads[i] {
                start = pc;
            }
            if start == pc {
                cache.clear();
            }
            inputs(op, |s| {
                if let R(r) = *s {
                    let k = r as usize;
                    if let Some(v) = copies[k] {
                        let time = written[k];
                        let valid = match v {
                            K(_) => defs[k] == 1 || time >= start,
                            R(src) => time >= start && written[src as usize] < time,
                        };
                        if valid {
                            *s = v;
                        }
                    }
                }
            });
            keep[i] = fold(op);
            if !keep[i] {
                continue;
            }
            if let Op::Branch {
                op: cmp,
                ty,
                a: K(a),
                b: K(b),
                when,
                to,
            } = *op
            {
                if (bin(cmp, ty, a, b) != 0) == when {
                    *op = Op::Jump { to };
                } else {
                    keep[i] = false;
                }
            } else if let Op::Guard {
                op: cmp,
                ty,
                a: K(a),
                b: K(b),
                trap,
            } = *op
            {
                if bin(cmp, ty, a, b) != 0 {
                    keep[i] = false;
                } else {
                    *op = Op::Trap { trap };
                }
            }
            if keep[i] {
                cache.apply(op, i, &mut keep);
            }
            for &mut r in outputs(op) {
                written[r as usize] = pc;
                copies[r as usize] = None;
            }
            if let Op::Set { d, s } = *op {
                copies[d as usize] = Some(s);
            }
            if matches!(
                op,
                Op::Jump { .. } | Op::Trap { .. } | Op::Exit { .. } | Op::Ret { .. }
            ) {
                start = pc + 1;
            }
        }
        clean(ops, &mut keep, &mut uses, &mut written);
    }
    params(m, &uses);
}
fn fold(op: &mut Op) -> bool {
    use Bin::*;
    let (d, s) = match *op {
        Op::Set { d, s } => (d, s),
        Op::Bin {
            op,
            ty,
            d,
            a: K(a),
            b: K(b),
        } => (d, K(bin(op, ty, a, b))),
        Op::Un { op, ty, d, a: K(a) } => (d, K(un(op, ty, a))),
        Op::Cast {
            from,
            to,
            d,
            a: K(a),
        } => (d, K(cast(from, to, a))),
        Op::Bin { op, ty, d, a, b } if !ty.float() => match (op, a, b) {
            (Add | Sub | Or | Xor | Shl | Shr, _, K(0)) | (Mul | Div, _, K(1)) => (d, a),
            (Add | Or | Xor, K(0), _) | (Mul, K(1), _) => (d, b),
            (And | Mul, _, K(0)) | (And | Mul, K(0), _) => (d, K(0)),
            (Rem, _, K(1)) => (d, K(0)),
            (Min, _, K(0)) | (Min, K(0), _) if matches!(ty, Ty::U(_)) => (d, K(0)),
            (Max, _, K(0)) if matches!(ty, Ty::U(_)) => (d, a),
            (Max, K(0), _) if matches!(ty, Ty::U(_)) => (d, b),
            (And | Or | Min | Max, _, _) if a == b => (d, a),
            (Sub | Xor | Ne | Lt | Gt, _, _) if a == b => (d, K(0)),
            (Eq | Le | Ge, _, _) if a == b => (d, K(1)),
            _ => return true,
        },
        Op::Bin {
            op: Div,
            ty: ty @ (Ty::F(32) | Ty::F(64)),
            d,
            a,
            b: K(kb),
        } => {
            if let Some(recip) = pow2_recip(ty, kb) {
                *op = Op::Bin {
                    op: Mul,
                    ty,
                    d,
                    a,
                    b: K(recip),
                };
            }
            return true;
        }
        _ => return true,
    };
    *op = Op::Set { d, s };
    s != R(d)
}

// For IEEE-754 binary floats, dividing by a normal power of 2 whose reciprocal
// is also a normal float is bit-for-bit identical to multiplying by 2^-e.
fn pow2_recip(ty: Ty, bits: u64) -> Option<u64> {
    let (frac, exp_bits, bias) = if ty == Ty::F(64) {
        (52u32, 11u32, 1023i32)
    } else {
        (23u32, 8u32, 127i32)
    };
    let mask = (1u64 << frac) - 1;
    let exp_mask = (1u64 << exp_bits) - 1;
    if bits & mask != 0 {
        return None;
    }
    let exp = ((bits >> frac) & exp_mask) as i32;
    let max_exp = exp_mask as i32 - 1;
    let recip_exp = 2 * bias - exp;
    if exp < 1 || exp > max_exp || recip_exp < 1 || recip_exp > max_exp {
        return None;
    }
    let sign = bits & (1u64 << (frac + exp_bits));
    Some(sign | ((recip_exp as u64) << frac))
}

pub(super) fn compact(ops: &mut Vec<Op>, keep: &[bool]) {
    let mut offsets = Vec::with_capacity(ops.len());
    let mut n = 0;
    ops.retain(|_| {
        let yes = keep[offsets.len()];
        offsets.push(n);
        n += u32::from(yes);
        yes
    });
    for op in ops {
        if let Some(t) = target(op) {
            *t = offsets[*t as usize];
        }
    }
}

fn clean(ops: &mut Vec<Op>, keep: &mut [bool], uses: &mut [usize], last: &mut [usize]) {
    let mut seen = vec![false; ops.len()];
    let mut loop_end = 0;
    for op in &mut *ops {
        for r in outputs(op) {
            last[*r as usize] = 0;
        }
    }
    let mut pending = vec![0];
    while let Some(mut i) = pending.pop() {
        while i < ops.len() && !seen[i] {
            seen[i] = true;
            if keep[i] {
                let op = &mut ops[i];
                inputs(op, |s| {
                    if let R(r) = s {
                        uses[*r as usize] += 1;
                        last[*r as usize] = last[*r as usize].max(i + 1);
                    }
                });
                if let Some(t) = target(op) {
                    if *t as usize <= i {
                        loop_end = loop_end.max(i + 1);
                    }
                    pending.push(*t as usize);
                }
                if matches!(
                    op,
                    Op::Jump { .. } | Op::Trap { .. } | Op::Exit { .. } | Op::Ret { .. }
                ) {
                    break;
                }
            }
            i += 1;
        }
    }
    let mut next = ops.len();
    for (i, op) in ops.iter_mut().enumerate().rev() {
        keep[i] &= seen[i];
        if !keep[i] {
            continue;
        }
        if let Op::Branch { to, .. } | Op::Jump { to } = op {
            keep[i] = (*to as usize) > next || (*to as usize) <= i;
        } else if !matches!(op, Op::Call { .. } | Op::Host { .. })
            && let [r] = outputs(op)
        {
            keep[i] = uses[*r as usize] != 0 && (i < loop_end || last[*r as usize] > i + 1);
        }
        if keep[i] {
            next = i;
        } else {
            inputs(op, |s| {
                if let R(r) = s {
                    uses[*r as usize] -= 1;
                }
            });
        }
    }
    compact(ops, keep);
}

fn params(m: &mut Module, uses: &[usize]) {
    let mut masks = Vec::new();
    for f in &mut m.funcs {
        let mask: Vec<_> = f.params.iter().map(|&r| uses[r as usize] != 0).collect();
        masks.push(mask);
        f.params.retain(|&r| uses[r as usize] != 0);
    }
    for op in m.funcs.iter_mut().flat_map(|f| &mut f.ops) {
        if let Op::Call { f, args, .. } = op
            && masks[*f as usize].contains(&false)
        {
            *args = args
                .iter()
                .zip(&masks[*f as usize])
                .filter_map(|(&s, &used)| used.then_some(s))
                .collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsigned_extrema_and_unit_remainder() {
        for (op, k, expected) in [
            (Bin::Min, 0, K(0)),
            (Bin::Max, 0, R(1)),
            (Bin::Rem, 1, K(0)),
        ] {
            let mut ins = Op::Bin {
                op,
                ty: U64,
                d: 0,
                a: R(1),
                b: K(k),
            };
            fold(&mut ins);
            assert!(matches!(ins,Op::Set{s,..} if s == expected));
        }
        let mut signed = Op::Bin {
            op: Bin::Max,
            ty: I64,
            d: 0,
            a: R(1),
            b: K(0),
        };
        fold(&mut signed);
        assert!(matches!(signed, Op::Bin { .. }));
    }
    #[test]
    fn overwritten_copy_and_constant_trap() {
        let mut m = Module {
            regs: vec![U64; 3],
            funcs: vec![Func {
                params: vec![0, 2],
                ops: vec![
                    Op::Set { d: 1, s: R(0) },
                    Op::Set { d: 0, s: K(9) },
                    Op::Bin {
                        op: Bin::Sub,
                        ty: U64,
                        d: 0,
                        a: R(0),
                        b: K(9),
                    },
                    Op::Branch {
                        op: Bin::Eq,
                        ty: U64,
                        a: R(0),
                        b: K(1),
                        when: true,
                        to: 6,
                    },
                    Op::Store {
                        ty: U64,
                        base: K(0),
                        i: K(0),
                        v: R(1),
                    },
                    Op::Guard {
                        op: Bin::Ne,
                        ty: U64,
                        a: R(0),
                        b: K(0),
                        trap: 17,
                    },
                    Op::Exit { v: R(2) },
                ],
                ..Func::default()
            }],
            ..Module::default()
        };
        simplify(&mut m);
        assert!(matches!(
            &m.funcs[0].ops[..],
            [
                Op::Set { d: 1, .. },
                Op::Store { v: R(1), .. },
                Op::Trap { trap: 17 }
            ]
        ));
        assert_eq!(m.funcs[0].params, [0]);
    }

    #[test]
    fn fold_float_div_by_pow2() {
        assert_eq!(
            pow2_recip(Ty::F(64), 64.0f64.to_bits()),
            Some(0.015625f64.to_bits())
        );
        assert_eq!(
            pow2_recip(Ty::F(32), (-8.0f32).to_bits() as u64),
            Some((-0.125f32).to_bits() as u64)
        );
        assert_eq!(pow2_recip(Ty::F(64), 3.0f64.to_bits()), None);
        assert_eq!(pow2_recip(Ty::F(64), 0.0f64.to_bits()), None);
        assert_eq!(pow2_recip(Ty::F(64), f64::INFINITY.to_bits()), None);
        let mut op = Op::Bin {
            op: Bin::Div,
            ty: Ty::F(64),
            d: 1,
            a: R(0),
            b: K(64.0f64.to_bits()),
        };
        assert!(fold(&mut op));
        assert!(matches!(
            op,
            Op::Bin {
                op: Bin::Mul,
                b: K(k),
                ..
            } if k == 0.015625f64.to_bits()
        ));
    }
}
