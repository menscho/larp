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
    fn flags(&self, ops: &mut [Op], threaded: bool) {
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
                        .skip(threaded, ops, k, i, d, r)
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

    fn skip(&self, threaded: bool, ops: &[Op], k: usize, i: Src, d: Reg, r: Reg) -> Option<Op> {
        if threaded {
            return None;
        }
        let R(index) = i else { return None };
        let Branch {
            op: Ne,
            ty: Ty::Bool,
            a,
            b: K(0),
            when: true,
            to,
        } = *ops.get(k + 1)?
        else {
            return None;
        };
        let j = to as usize;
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
        let cap = match ops.get(*back as usize)? {
            Guard {
                op: Lt,
                ty: U,
                a,
                b,
                ..
            } if *back as usize + 1 == k && *a == i && self.edges[k] == 0 => *b,
            _ if *back as usize == k => *n,
            _ => return None,
        };
        if a != R(d)
            || *next != index
            || *old != i
            || *lhs != i
            || *n == i
            || *n == R(d)
            || cap == i
        {
            return None;
        }
        Some(kernel(
            Host::Vector("host_next_clear"),
            &[R(r), i, *n, cap],
            &[index, d],
        ))
    }

    fn stride(&self, ops: &mut [Op], start: usize, end: usize, test: Reg, n: Src) -> Option<()> {
        let k = end.checked_sub(3)?;
        let [
            Op::Store {
                ty: Ty::Bool,
                base: R(base),
                i: R(i),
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
        ] = ops.get(k..end)?
        else {
            return None;
        };
        let cap = match ops.get(start..k)? {
            [
                Guard {
                    op: Lt,
                    ty: U,
                    a,
                    b,
                    ..
                },
            ] if *a == R(*i) => *b,
            [] => n,
            _ => return None,
        };
        if *old != R(*i)
            || *t != *tmp
            || *d != *i
            || (test != *i && test != *t)
            || [R(*base), *step, cap, n]
                .iter()
                .any(|v| *v == R(*i) || *v == R(*t))
            || !self.closed(&ops[start..=end], &[*i])
        {
            return None;
        }
        // Return to the scalar guard when the next mark exceeds the view.
        let (base, i, step, t) = (*base, *i, *step, *t);
        ops[k] = Bin {
            op: Min,
            ty: U,
            d: t,
            a: cap,
            b: n,
        };
        ops[k + 1] = kernel(
            Host::Vector("host_mark"),
            &[R(base), R(i), R(t), step],
            &[t],
        );
        Some(())
    }

    // Range analysis removed both guards and loop motion formed row pointers.
    // Accept only straight-line invariant arithmetic after the initialization.
    fn axpy(&self, ops: &mut [Op], start: usize, end: usize, i: Reg, len: Src) -> Option<()> {
        let [
            Load {
                ty: Ty::F(64),
                base: dst,
                i: x,
                d: old,
            },
            Load {
                ty: Ty::F(64),
                base: src,
                i: y,
                d: value,
            },
            Bin {
                op: Mul,
                ty: Ty::F(64),
                a: scale,
                b,
                d: prod,
            },
            Bin {
                op: Add,
                ty: Ty::F(64),
                a: left,
                b: right,
                d,
            },
            Op::Store {
                ty: Ty::F(64),
                base: out,
                i: at,
                v,
            },
        ] = &ops[start..end - 1]
        else {
            return None;
        };
        let args = [*dst, *src, len, *scale];
        if !matches!(len,K(n) if n>=8)
            || *x != R(i)
            || *y != *x
            || *b != R(*value)
            || *left != R(*old)
            || *right != R(*prod)
            || out != dst
            || at != x
            || *v != R(*d)
            || ops[start..end]
                .iter()
                .filter_map(super::pure)
                .any(|r| args.contains(&R(r)))
            || !self.closed(&ops[start..=end], &[i])
        {
            return None;
        }
        let mut init = start.checked_sub(1)?;
        while matches!(ops[init],Bin {d,..} if d!=i) && self.edges[init] == 0 {
            init = init.checked_sub(1)?;
        }
        if !matches!(ops[init],Set {d,s:K(0)} if d==i) {
            return None;
        }
        ops[start] = kernel(Host::Vector("host_axpy"), &args, &[]);
        ops[start + 1] = Set { d: i, s: len };
        ops[start + 2..=end].fill(Set { d: i, s: R(i) });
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

    fn starts_at_zero(&self, ops: &[Op], start: usize, end: usize, i: Reg, n: Src) -> Option<()> {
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
        Some(())
    }

    // An early exit sets the user's destination only on a hit.
    fn find(&self, ops: &mut [Op], start: usize, end: usize, i: Reg, n: Src) -> Option<()> {
        self.starts_at_zero(ops, start, end, i, n)?;
        let body = match &ops[start..end - 1] {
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
            body => body,
        };
        let [
            Load {
                ty: Ty::U(8),
                base,
                i: index,
                d,
            },
            Branch {
                op: Eq,
                ty: Ty::U(8),
                a: value,
                b: key,
                when: false,
                to,
            },
            Set { d: out, s },
            Jump { to: stop },
        ] = body
        else {
            return None;
        };
        if *index != R(i)
            || *value != R(*d)
            || *to as usize != end - 1
            || *s != R(i)
            || *stop as usize != end + 1
            || [*base, *key, n].contains(&R(i))
            || !self.closed(&ops[start..=end], &[i, *out])
        {
            return None;
        }
        let (out, stop) = (*out, *stop);
        ops[start] = kernel(Host::Find8, &[*base, n, *key], &[i]);
        ops[start + 1] = Branch {
            op: Eq,
            ty: U,
            a: R(i),
            b: n,
            when: true,
            to: stop,
        };
        ops[start + 2] = Set { d: out, s: R(i) };
        ops[start + 3..=end].fill(Set { d: i, s: R(i) });
        Some(())
    }

    fn bytes(&self, ops: &mut [Op], start: usize, end: usize, i: Reg, n: Src) -> Option<()> {
        self.starts_at_zero(ops, start, end, i, n)?;
        if self.weighted(ops, start, end, i, n).is_some() {
            return Some(());
        }
        let strip = |body: &[Op]| match body.first() {
            Some(Guard {
                op: Lt,
                ty: U,
                a,
                b,
                ..
            }) if *a == R(i) && *b == n => 1,
            _ => 0,
        };
        let body = &ops[start..end - 1];
        let body = &body[strip(body)..];
        let (h, args) = match body {
            [
                Op::Store {
                    ty: Ty::U(8),
                    base,
                    i: index,
                    v,
                },
            ] if *index == R(i) => (Host::Vector("host_map8"), vec![*base, n, *v, K(0)]),
            [
                Load {
                    ty: Ty::U(8),
                    base: src,
                    i: at,
                    d,
                },
                tail @ ..,
            ] if *at == R(i) => match &tail[strip(tail)..] {
                [
                    Op::Store {
                        ty: Ty::U(8),
                        base,
                        i: index,
                        v,
                    },
                ] if *index == R(i) && *v == R(*d) => (Host::Copy, vec![*src, n, *base]),
                [
                    Bin {
                        op: Add,
                        ty: Ty::U(8),
                        d: t,
                        a,
                        b,
                    },
                    Op::Store {
                        ty: Ty::U(8),
                        base,
                        i: index,
                        v,
                    },
                ] if *index == R(i) && base == src && *a == R(*d) && *v == R(*t) => {
                    (Host::Vector("host_map8"), vec![*base, n, *b, K(1)])
                }
                _ => return self.reduce(ops, start, end, i, n),
            },
            _ => return self.reduce(ops, start, end, i, n),
        };
        if !self.closed(&ops[start..=end], &[i])
            || ops[start..end]
                .iter()
                .filter_map(super::pure)
                .any(|r| args.contains(&R(r)))
        {
            return None;
        }
        ops[start] = kernel(h, &args, &[]);
        ops[start + 1] = Set { d: i, s: n };
        ops[start + 2..=end].fill(Set { d: i, s: R(i) });
        Some(())
    }

    fn weighted(&self, ops: &mut [Op], start: usize, end: usize, i: Reg, n: Src) -> Option<()> {
        let [
            Bin {
                op: And,
                ty: U,
                a,
                b: K(mask),
                d: weight,
            },
            Load {
                ty: Ty::U(8),
                base,
                i: index,
                d: byte,
            },
            Cast {
                from: Ty::U(8),
                to: U,
                a: input,
                d: wide,
            },
            Bin {
                op: Mul,
                ty: U,
                a: x,
                b: y,
                d: product,
            },
            Bin {
                op: Add,
                ty: U,
                a: old,
                b: value,
                d: sum,
            },
        ] = &ops[start..end - 1]
        else {
            return None;
        };
        if *mask > 31
            || *a != R(i)
            || *index != R(i)
            || *input != R(*byte)
            || *x != R(*weight)
            || *y != R(*wide)
            || *old != R(*sum)
            || *value != R(*product)
            || *sum == i
            || ops[start..end]
                .iter()
                .filter_map(super::pure)
                .any(|r| [*base, n].contains(&R(r)))
            || !self.closed(&ops[start..=end], &[*sum, i])
        {
            return None;
        }
        let sum = *sum;
        ops[start] = kernel(
            Host::Vector("host_weighted"),
            &[*base, n, K(*mask), R(sum)],
            &[sum],
        );
        ops[start + 1] = Set { d: i, s: n };
        ops[start + 2..=end].fill(Set { d: i, s: R(i) });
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
        let mut args = vec![*base, n];
        let (h, input, rest) = match rest {
            [
                Bin {
                    op,
                    ty: t,
                    a,
                    b,
                    d: key,
                },
                tail @ ..,
            ] if *t == *ty && *a == R(*d) && op.compares() => {
                args.push(*b);
                let h = if *op == Eq {
                    Host::Count8
                } else if *ty == Ty::U(8) {
                    // Count below the threshold, optionally including it or inverting the result.
                    args.push(K(match op {
                        Lt => 0,
                        Le => 1,
                        Ge => 2,
                        Gt => 3,
                        Ne => 4,
                        _ => return None,
                    }));
                    Host::Vector("host_compare8")
                } else {
                    return None;
                };
                (h, *key, tail)
            }
            _ => (Host::Sum8, *d, rest),
        };
        let cast = if h == Host::Sum8 { *ty } else { Ty::Bool };
        let (wide, rest) = match rest {
            [Cast { from, to: U, d, a }, tail @ ..] if *from == cast && *a == R(input) => {
                (*d, tail)
            }
            _ if cast == Ty::Bool => (input, rest),
            _ => return None,
        };
        let [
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
        if *b != R(wide)
            || !match tail {
                [] => out == sum,
                [Set { d, s: R(t) }] => d == sum && t == out,
                _ => false,
            }
        {
            return None;
        }
        let sum = *sum;
        if i == sum
            || wide == sum
            || wide == i
            || ops[start..end]
                .iter()
                .filter_map(super::pure)
                .any(|r| args.contains(&R(r)))
            || !self.closed(&ops[start..=end], &[sum, i])
        {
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

pub(super) fn rewrite(ops: &mut [Op], names: usize, local: impl Fn(Reg) -> usize, threaded: bool) {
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
            || facts.edges[end] != 0
            || facts.edges[start + 1..end - 1].iter().any(|e| *e != 0)
        {
            continue;
        }
        if matches!(ops[end-1],Bin {op:Add,ty:U,d,a:R(r),b:K(1)} if r==i && d==i) {
            if facts.edges[end - 1] == 1 {
                facts.find(ops, start, end, i, n);
            } else if facts.edges[end - 1] == 0 && facts.axpy(ops, start, end, i, n).is_none() {
                facts.bytes(ops, start, end, i, n);
            }
        } else if facts.edges[end - 1] == 0 {
            facts.stride(ops, start, end, i, n);
        }
    }
    facts.flags(ops, threaded);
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
        let mut m = p.module.unwrap().ok().unwrap();
        crate::ir::opt::optimize(&mut m);
        m.funcs.into_iter().any(|mut f| {
            rewrite(&mut f.ops, m.regs.len(), |r| r as usize, false);
            f.ops
                .iter()
                .any(|o| matches!(o,Op::Host{h,..} if *h==kernel))
        })
    }

    #[test]
    fn weighted() {
        assert!(uses(
            include_str!("../../bench/kernels/histogram.larp"),
            Host::Vector("host_weighted")
        ));
    }

    #[test]
    fn rows() {
        assert!(uses(
            include_str!("../../bench/kernels/matmul.larp"),
            Host::Vector("host_axpy")
        ));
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
    fn search() {
        assert!(uses(
            "(buf b u8 130) (put b 63 42)
            (for v 41 44
              (var at 999)
              (let key (u8 v))
              (for i 0 (len b)
                (if (== (get b i) key) (do (set at i) (break))))
              (print at))",
            Host::Find8
        ));
    }

    #[test]
    fn byte_maps() {
        let map = Host::Vector("host_map8");
        assert!(uses(
            "(buf a u8 1027) (map x a (+ x 1)) (print (sum a))",
            map
        ));
        assert!(uses(
            "(buf a u8 1027) (for j 0 1027 (put a j 42)) (print (sum a))",
            map
        ));
        assert!(!uses(
            "(buf a u8 1027) (for j 0 1027 (put a j (u8 j))) (print (sum a))",
            map
        ));
    }

    #[test]
    fn comparisons() {
        let cmp = Host::Vector("host_compare8");
        assert!(uses(include_str!("../../bench/held/utf8.larp"), cmp));
        assert!(uses(
            "(buf a u8 256) (print (count x a (== x 7)))",
            Host::Count8
        ));
        assert!(!uses("(buf a u8 256) (print (count x a (< x x)))", cmp));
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
