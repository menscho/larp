//! Replace closed loops only in the native copy of a function. Keep instruction
//! numbers stable for incoming edges and leave all observable guards in place.
use super::{reads, target, writes};
use crate::ir::{
    Bin::*,
    Host, Op, Reg,
    Src::{self, K, R},
    Ty,
};
use Op::{Bin, Branch, Cast, Guard, Jump, Load, Set};

const U: Ty = Ty::U(64);

fn kernel(h: Host, args: &[Src], d: &[Reg]) -> Op {
    Op::Host {
        h,
        args: args.into(),
        d: d.into(),
    }
}

struct Facts<F> {
    local: F,
    reads: Vec<usize>,
    writes: Vec<usize>,
    edges: Vec<usize>,
}

impl<F: Fn(Reg) -> usize> Facts<F> {
    // All temporaries must be private, defined before use and assigned once.
    fn closed(&self, body: &[Op], carried: &[Reg]) -> bool {
        for (i, op) in body.iter().enumerate() {
            let mut ok = true;
            writes(op, |r| {
                if carried.contains(&r) {
                    return;
                }
                let k = (self.local)(r);
                let mut n = 0;
                for o in &body[i + 1..] {
                    reads(o, |s| n += usize::from(r == s));
                }
                ok &= self.writes[k] == 1 && self.reads[k] == n;
            });
            if !ok {
                return false;
            }
        }
        true
    }

    // A bit representation is private to one allocation. Count *all* uses:
    // passing the buffer, taking a slice or observing its bytes rules it out.
    fn flags(&self, ops: &mut [Op]) {
        let mut uses = vec![0; self.reads.len()];
        let mut local = vec![false; uses.len()];
        let mut strided = local.clone();
        let base = |op: &Op| match op {
            Load {
                ty: Ty::Bool, base, ..
            }
            | Op::Store {
                ty: Ty::Bool, base, ..
            } => Some(*base),
            Op::Host {
                h: Host::Zero,
                args,
                ..
            } if matches!(&**args, [_, K(_)]) => Some(args[0]),
            Op::Host {
                h: Host::Count8 | Host::Vector("host_mark"),
                args,
                ..
            } => Some(args[0]),
            _ => None,
        };
        for op in ops.iter() {
            if let Op::Addr { d, data: false, .. } = op {
                local[(self.local)(*d)] = true;
            }
            if let Some(R(r)) = base(op) {
                let k = (self.local)(r);
                uses[k] += 1;
                strided[k] |= matches!(
                    op,
                    Op::Host {
                        h: Host::Vector("host_mark"),
                        ..
                    }
                );
            }
        }
        for k in 0..ops.len() {
            let Some(R(r)) = base(&ops[k]) else { continue };
            let t = (self.local)(r);
            if !local[t] || !strided[t] || self.writes[t] != 1 || uses[t] != self.reads[t] {
                if let Op::Host {
                    h: h @ Host::Vector("host_mark"),
                    ..
                } = &mut ops[k]
                {
                    *h = Host::Vector("host_mark_bytes");
                }
                continue;
            }
            match &mut ops[k] {
                Load { d, i, .. } => {
                    let (d, i) = (*d, *i);
                    ops[k] = self
                        .skip(ops, k, i, d, r)
                        .unwrap_or_else(|| kernel(Host::Vector("host_bit"), &[R(r), i], &[d]));
                }
                Op::Store { i, v, .. } => {
                    ops[k] = kernel(Host::Vector("host_put_bit"), &[R(r), *i, *v], &[])
                }
                Op::Host {
                    h: Host::Zero,
                    args,
                    ..
                } => {
                    if let K(n) = args[1] {
                        args[1] = K(n.div_ceil(8));
                    }
                }
                Op::Host {
                    h: h @ Host::Count8,
                    ..
                } => *h = Host::Vector("host_count_bits"),
                _ => (),
            }
        }
    }

    fn skip(&self, ops: &[Op], k: usize, i: Src, d: Reg, r: Reg) -> Option<Op> {
        let R(index) = i else { return None };
        let Guard {
            op: Lt,
            ty: U,
            a,
            b: cap,
            ..
        } = ops[k.checked_sub(1)?]
        else {
            return None;
        };
        let [
            Branch {
                op: Ne,
                ty: Ty::Bool,
                a: test,
                b: K(0),
                when: false,
                to,
            },
            Jump { to: inc },
        ] = ops.get(k + 1..k + 3)?
        else {
            return None;
        };
        let j = *inc as usize;
        let [
            Bin {
                op: Add,
                ty: U,
                d: next,
                a: old,
                b: K(1),
            },
            Branch {
                op: Lt,
                ty: U,
                a: lhs,
                b: n,
                when: true,
                to: back,
            },
        ] = ops.get(j..j + 2)?
        else {
            return None;
        };
        if a != i
            || *test != R(d)
            || *to as usize != k + 3
            || *next != index
            || *old != i
            || *lhs != i
            || *back as usize != k - 1
            || *n == i
            || *n == R(d)
            || cap == i
            || self.edges[k] != 0
        {
            return None;
        }
        Some(kernel(
            Host::Vector("host_next_clear"),
            &[R(r), i, *n, cap],
            &[index, d],
        ))
    }

    fn stride(&self, ops: &mut [Op], start: usize, end: usize, i: Reg, n: Src) -> Option<()> {
        let [
            Guard {
                op: Lt,
                ty: U,
                a,
                b: cap,
                ..
            },
            Op::Store {
                ty: Ty::Bool,
                base,
                i: index,
                v: K(1),
            },
            Bin {
                op: Add,
                ty: U,
                d: t,
                a: old,
                b: step,
            },
            Set { d, s: R(tmp) },
        ] = &ops[start..end]
        else {
            return None;
        };
        if *a != R(i)
            || *index != R(i)
            || *old != R(i)
            || *t != *tmp
            || *d != i
            || [*base, *step, *cap, n].contains(&R(i))
            || !self.closed(&ops[start..=end], &[i])
        {
            return None;
        }
        // Stop at the first unproven index. The original loop backedge and
        // guard then report precisely the scalar trap, including its position.
        let (base, step, cap, t) = (*base, *step, *cap, *t);
        ops[start + 1] = Bin {
            op: Min,
            ty: U,
            d: t,
            a: cap,
            b: n,
        };
        ops[start + 2] = kernel(Host::Vector("host_mark"), &[base, R(i), R(t), step], &[i]);
        ops[start + 3] = Set { d: i, s: R(i) };
        Some(())
    }

    fn digits(&self, ops: &mut [Op], k: usize) -> Option<()> {
        let start = k.checked_sub(4)?;
        let [
            Op::Host {
                h: Host::Digits(None),
                args,
                d,
            },
            Guard {
                op: Ne,
                ty: U,
                a,
                b: K(2),
                ..
            },
            Branch {
                op: Eq,
                ty: U,
                a: status,
                b: K(0),
                when: true,
                to,
            },
            Bin {
                op: Add,
                ty: U,
                d: sum,
                a: acc,
                b: value,
            },
            Jump { to: back },
        ] = &ops[start..=k]
        else {
            return None;
        };
        let [state, p, cap] = **args else { return None };
        let [code, val] = **d else { return None };
        let Op::Host {
            h: Host::Zero,
            args: zero,
            ..
        } = &ops[start.checked_sub(1)?]
        else {
            return None;
        };
        if zero.as_ref() != [state, K(crate::ir::STATE)]
            || *back as usize != start
            || *to as usize != k + 1
            || *a != R(code)
            || *status != *a
            || *value != R(val)
            || *acc != R(*sum)
            || args.contains(acc)
            || self.edges[start] != 1
            || self.edges[start + 1..=k].iter().any(|e| *e != 0)
            || !self.closed(&ops[start..=k], &[*sum])
        {
            return None;
        }
        let sum = *sum;
        ops[start] = kernel(
            Host::Vector("host_sum_digits"),
            &[state, p, cap, R(sum)],
            &[code, sum],
        );
        ops[start + 2..=k].fill(Set { d: sum, s: R(sum) });
        Some(())
    }

    fn reduce(&self, ops: &mut [Op], start: usize, end: usize, i: Reg, n: Src) -> Option<()> {
        let body = &ops[start..end - 1];
        let body = match body {
            [
                Guard {
                    op: Lt,
                    ty: U,
                    a,
                    b,
                    ..
                },
                tail @ ..,
            ] if *a == R(i) && *b == n => tail,
            other => other,
        };
        let [
            Load {
                ty,
                base,
                i: index,
                d,
            },
            rest @ ..,
        ] = body
        else {
            return None;
        };
        if *index != R(i) || !matches!(ty, Ty::U(8) | Ty::Bool) {
            return None;
        }
        let (h, args, input, rest) = match rest {
            [
                Bin {
                    op: Eq,
                    ty: t,
                    a,
                    b,
                    d: key,
                },
                tail @ ..,
            ] if *t == *ty && *a == R(*d) => (Host::Count8, vec![*base, n, *b], *key, tail),
            _ => (Host::Sum8, vec![*base, n], *d, rest),
        };
        let [
            Cast {
                from,
                to: U,
                d: wide,
                a,
            },
            Bin {
                op: Add,
                ty: U,
                d: out,
                a: R(sum),
                b,
            },
            tail @ ..,
        ] = rest
        else {
            return None;
        };
        let cast = if h == Host::Count8 { Ty::Bool } else { *ty };
        if *from != cast
            || *a != R(input)
            || *b != R(*wide)
            || !match tail {
                [] => out == sum,
                [Set { d, s: R(t) }] => d == sum && t == out,
                _ => false,
            }
        {
            return None;
        }
        let (sum, wide) = (*sum, *wide);
        if args.contains(&R(i))
            || args.contains(&R(sum))
            || i == sum
            || !self.closed(&ops[start..=end], &[sum, i])
        {
            return None;
        }
        let mut init = start.checked_sub(1)?;
        match ops[init] {
            Branch {
                op: Lt,
                ty: U,
                a: K(0),
                b,
                when: false,
                to,
            } if b == n && to as usize == end + 1 && self.edges[init] == 0 => {
                init = init.checked_sub(1)?
            }
            _ if matches!(n,K(v) if v>0) => (),
            _ => return None,
        }
        if !matches!(ops[init],Set {d,s:K(0)} if d==i) {
            return None;
        }
        ops[start] = kernel(h, &args, &[wide]);
        ops[start + 1] = Bin {
            op: Add,
            ty: U,
            d: sum,
            a: R(sum),
            b: R(wide),
        };
        ops[start + 2] = Set { d: i, s: n };
        ops[start + 3..=end].fill(Set { d: sum, s: R(sum) });
        Some(())
    }
}

pub(super) fn rewrite(ops: &mut [Op], names: usize, local: impl Fn(Reg) -> usize) {
    let mut facts = Facts {
        local,
        reads: vec![0; names],
        writes: vec![0; names],
        edges: vec![0; ops.len() + 1],
    };
    for op in ops.iter() {
        reads(op, |r| facts.reads[(facts.local)(r)] += 1);
        writes(op, |r| facts.writes[(facts.local)(r)] += 1);
        if let Some(t) = target(op) {
            facts.edges[t] += 1;
        }
    }
    for end in 0..ops.len() {
        if let Jump { to } = ops[end]
            && to as usize <= end
        {
            facts.digits(ops, end);
        }
        let Branch {
            op: Lt,
            ty: U,
            a: R(i),
            b: n,
            when: true,
            to,
        } = ops[end]
        else {
            continue;
        };
        let start = to as usize;
        if start + 2 > end
            || facts.edges[start] != 1
            || facts.edges[start + 1..=end].iter().any(|e| *e != 0)
        {
            continue;
        }
        if matches!(ops[end-1],Bin {op:Add,ty:U,d,a:R(r),b:K(1)} if r==i && d==i) {
            facts.reduce(ops, start, end, i, n);
        } else {
            facts.stride(ops, start, end, i, n);
        }
    }
    facts.flags(ops);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        program::{Goal, compile},
        syntax,
    };

    fn uses(src: &str, kernel: Host) -> bool {
        let nodes = syntax::parse(src).unwrap();
        let p = compile(&nodes, Goal::Run(false), None, None).unwrap();
        let m = p.module.unwrap().ok().unwrap();
        m.funcs.into_iter().any(|mut f| {
            rewrite(&mut f.ops, m.regs.len(), |r| r as usize);
            f.ops
                .iter()
                .any(|o| matches!(o,Op::Host{h,..} if *h==kernel))
        })
    }

    #[test]
    fn flags() {
        assert!(uses(
            include_str!("../../bench/sieve.larp"),
            Host::Vector("host_next_clear")
        ));
        assert!(uses(
            include_str!("../../bench/sieve_fast.larp"),
            Host::Vector("host_count_bits")
        ));
    }

    #[test]
    fn reductions() {
        assert!(uses(
            include_str!("../../examples/lines.larp"),
            Host::Count8
        ));
        assert!(uses(
            "(print (sum (ints)))",
            Host::Vector("host_sum_digits")
        ));
        assert!(!uses(
            "(buf b u8 5) (var n 0) (for i 0 6 (set n (+ n (u64 (get b i))))) (print n)",
            Host::Sum8
        ));
    }
}
