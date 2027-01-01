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

// Single-view kernels. The wide modes agree with LANES in host.c.
#[derive(Clone, Copy)]
enum Action {
    Fill,
    Add,
    Sub,
    Mul,
    Count,
    Find,
    Sum,
}

fn lanes(ty: Ty, action: Action, base: Src, n: Src, key: Src) -> Option<(Host, Vec<Src>)> {
    let name = match ty {
        Ty::U(32) => "host_u32",
        U => "host_u64",
        Ty::F(32) => "host_f32",
        Ty::F(64) => "host_f64",
        Ty::U(8) | Ty::Bool => {
            return Some(match action {
                Action::Fill | Action::Add if ty != Ty::Bool => (
                    Host::Vector("host_map8"),
                    vec![base, n, key, K(action as u64)],
                ),
                Action::Count => (Host::Count8, vec![base, n, key]),
                Action::Find if ty != Ty::Bool => (Host::Find8, vec![base, n, key]),
                Action::Sum => (Host::Sum8, vec![base, n]),
                _ => return None,
            });
        }
        _ => return None,
    };
    Some((Host::Vector(name), vec![base, n, key, K(action as u64)]))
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

    // Keep inclusive u64 bounds through straight-line arithmetic and short
    // nested loops. At every other join discard the whole environment.
    fn ranges(&self, ops: &[Op]) -> Vec<bool> {
        let mut safe = vec![false; ops.len()];
        let mut ends = vec![0; ops.len()];
        for (end, op) in ops.iter().enumerate() {
            if let Branch {
                op: Lt,
                ty: U,
                a: R(_),
                b: K(_),
                when: true,
                to,
            } = op
            {
                let start = *to as usize;
                if start < end && end - start <= 96 && self.edges[start] == 1 {
                    ends[start] = end;
                }
            }
        }
        let mut values = vec![None::<(u64, u64)>; self.reads.len()];
        let mut dirty = Vec::new();
        let k = &self.local;
        for (pc, op) in ops.iter().enumerate() {
            if self.edges[pc] != 0 {
                let end = ends[pc];
                if end != 0
                    && let Branch {
                        a: R(i), b: K(n), ..
                    } = ops[end]
                    && let Some((lo, hi)) = values[k(i)]
                    && hi < n
                    && matches!(ops[end-1],Bin {op:Add,ty:U,d,a:R(r),b:K(1)} if d==i && r==i)
                    && self.writes[k(i)] == 2
                    && self.edges[pc..=end].iter().sum::<usize>()
                        == ops[pc..=end]
                            .iter()
                            .filter_map(target)
                            .filter(|t| (pc..=end).contains(t))
                            .count()
                {
                    // Only the preheader and the latch enter this loop.
                    // Kill everything except invariants and the counter.
                    for inner in &ops[pc..=end] {
                        writes(inner, |r| values[k(r)] = None);
                    }
                    values[k(i)] = Some((lo, n - 1));
                    safe[end] = true;
                } else {
                    for r in dirty.drain(..) {
                        values[r] = None;
                    }
                }
            }
            let get = |v| match v {
                K(c) => Some((c, c)),
                R(r) => values[k(r)],
            };
            let result = match *op {
                Set { s, .. } => get(s),
                Bin {
                    op, ty: U, a, b, ..
                } => get(a).zip(get(b)).and_then(|((l, h), (x, y))| {
                    Some(match op {
                        Add => (l.checked_add(x)?, h.checked_add(y)?),
                        Sub => (l.checked_sub(y)?, h.checked_sub(x)?),
                        Mul => (l.checked_mul(x)?, h.checked_mul(y)?),
                        _ => return None,
                    })
                }),
                Op::Host {
                    h: Host::Read,
                    ref args,
                    ..
                } => get(args[1]).map(|(_, n)| (0, n)),
                Guard {
                    op: Lt,
                    ty: U,
                    a: R(r),
                    b: K(n),
                    ..
                } => {
                    safe[pc] = values[k(r)].is_some_and(|(_, h)| h < n);
                    None
                }
                _ => None,
            };
            writes(op, |r| {
                let j = k(r);
                if result.is_some() && values[j].is_none() {
                    dirty.push(j);
                }
                values[j] = result;
            });
        }
        safe
    }

    // Sum bit counts over one buffer or the XOR of two ranges. When
    // starting at a lag, the second index runs from zero to n-lag.
    fn popcounts(&self, ops: &mut [Op], start: usize, end: usize, i: Reg, n: Src) -> Option<()> {
        let [
            Load {
                ty: U,
                base: p,
                i: at,
                d: x,
            },
            rest @ ..,
        ] = &ops[start..end - 1]
        else {
            return None;
        };
        if *at != R(i) {
            return None;
        }
        let (q, lag, value, rest) = match rest {
            [
                Bin {
                    op: Sub,
                    ty: U,
                    d: j,
                    a,
                    b,
                },
                Guard {
                    op: Lt,
                    ty: U,
                    a: test,
                    b: cap,
                    ..
                },
                Load {
                    ty: U,
                    base: q,
                    i: index,
                    d: y,
                },
                Bin {
                    op: Xor,
                    ty: U,
                    d,
                    a: left,
                    b: right,
                },
                rest @ ..,
            ] if *a == R(i)
                && *test == R(*j)
                && *cap == n
                && *index == *test
                && *left == R(*x)
                && *right == R(*y) =>
            {
                (*q, *b, *d, rest)
            }
            [
                Load {
                    ty: U,
                    base: q,
                    i: index,
                    d: y,
                },
                Bin {
                    op: Xor,
                    ty: U,
                    d,
                    a,
                    b,
                },
                rest @ ..,
            ] if *index == R(i) && *a == R(*x) && *b == R(*y) => (*q, K(0), *d, rest),
            _ => (K(0), K(0), *x, rest),
        };
        let [
            Op::Un {
                op: crate::ir::Un::Popcnt,
                ty: U,
                d: bits,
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
        if *a != R(value)
            || *b != R(*bits)
            || *sum == i
            || *out == i
            || !matches!(ops[start.checked_sub(1)?],Set {d,s} if d==i && s==lag)
            || !match tail {
                [] => out == sum,
                [Set { d, s }] => d == sum && *s == R(*out),
                _ => false,
            }
        {
            return None;
        }
        let args = [*p, q, n, lag];
        if ops[start..end]
            .iter()
            .filter_map(super::pure)
            .any(|r| args.contains(&R(r)))
            || !self.closed(&ops[start..=end], &[i, *sum, *out])
        {
            return None;
        }
        let (out, sum, bits) = (*out, *sum, *bits);
        ops[start] = kernel(Host::Vector("host_popcounts"), &args, &[bits]);
        ops[start + 1] = Bin {
            op: Add,
            ty: U,
            d: out,
            a: R(sum),
            b: R(bits),
        };
        ops[start + 2] = Set { d: sum, s: R(out) };
        ops[start + 3] = Set { d: i, s: n };
        ops[start + 4..=end].fill(Set { d: i, s: R(i) });
        Some(())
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

    // A unit-stride traversal with one optional load. Every removed guard
    // must check this exact range. A second view is allowed only for a
    // forward byte copy, which preserves overlapping dependencies.
    fn linear(&self, ops: &mut [Op], start: usize, end: usize, i: Reg, n: Src) -> Option<()> {
        self.starts_at_zero(ops, start, end, i, n)?;
        let skip = |body: &[Op]| {
            usize::from(matches!(body.first(),
            Some(Guard {op:Lt, ty:U,a,b,..}) if *a==R(i) && *b==n))
        };
        let body = &ops[start..end - 1];
        let body = &body[skip(body)..];
        let back = self.edges[end - 1];
        let mut carried = vec![i];
        let mut result = vec![];
        let mut after = vec![Set { d: i, s: n }];
        let (h, args) = if let [Op::Store { ty, base, i: at, v }] = body {
            if back != 0 || *at != R(i) {
                return None;
            }
            lanes(*ty, Action::Fill, *base, n, *v)?
        } else {
            let [Load { ty, base, i: at, d }, tail @ ..] = body else {
                return None;
            };
            if *at != R(i) {
                return None;
            }
            let (ty, base, x) = (*ty, *base, R(*d));
            let tail = &tail[skip(tail)..];
            match tail {
                [
                    Op::Store {
                        ty: Ty::U(8),
                        base: dst,
                        i: at,
                        v,
                    },
                ] if back == 0 && ty == Ty::U(8) && *at == R(i) && *v == x => {
                    (Host::Copy, vec![base, n, *dst])
                }
                [
                    Bin { op, ty: t, a, b, d },
                    Op::Store {
                        ty: u,
                        base: dst,
                        i: at,
                        v,
                    },
                ] if back == 0
                    && *t == ty
                    && *u == ty
                    && *dst == base
                    && *at == R(i)
                    && *v == R(*d)
                    && *a == x =>
                {
                    let action = match op {
                        Add => Action::Add,
                        Sub => Action::Sub,
                        Mul => Action::Mul,
                        _ => return None,
                    };
                    lanes(ty, action, base, n, *b)?
                }
                [
                    Branch {
                        op: Eq,
                        ty: t,
                        a,
                        b,
                        when: false,
                        to,
                    },
                    Set { d: out, s },
                    Jump { to: stop },
                ] if back == 1
                    && *t == ty
                    && *a == x
                    && *s == R(i)
                    && *to as usize == end - 1
                    && *stop as usize == end + 1 =>
                {
                    // A user loop leaves its destination untouched on a miss.
                    carried.push(*out);
                    result.push(i);
                    after = vec![
                        Branch {
                            op: Eq,
                            ty: U,
                            a: R(i),
                            b: n,
                            when: true,
                            to: *stop,
                        },
                        Set { d: *out, s: R(i) },
                    ];
                    lanes(ty, Action::Find, base, n, *b)?
                }
                [
                    Set { d: out, s },
                    Branch {
                        op: Eq,
                        ty: t,
                        a,
                        b,
                        when: true,
                        to,
                    },
                ] if back == 0
                    && *t == ty
                    && *a == x
                    && *s == R(i)
                    && *to as usize == end + 2
                    && matches!(ops.get(end+1),Some(Set {d,s}) if d==out && *s==n) =>
                {
                    carried.push(*out);
                    result.push(i);
                    after = vec![Set { d: *out, s: R(i) }, Jump { to: *to }];
                    lanes(ty, Action::Find, base, n, *b)?
                }
                _ if back == 0 => {
                    let (input, from, cmp, rest) = match tail {
                        [Bin { op, ty: t, a, b, d }, rest @ ..]
                            if *t == ty && *a == x && op.compares() =>
                        {
                            (R(*d), Ty::Bool, Some((*op, *b)), rest)
                        }
                        _ => (x, ty, None, tail),
                    };
                    let acc = if matches!(from, Ty::F(_)) {
                        Ty::F(64)
                    } else {
                        U
                    };
                    let (wide, rest) = match rest {
                        [Cast { from: f, to, d, a }, rest @ ..]
                            if *f == from && *to == acc && *a == input =>
                        {
                            (R(*d), rest)
                        }
                        _ if from != Ty::F(32) => (input, rest),
                        _ => return None,
                    };
                    let [
                        Bin {
                            op: Add,
                            ty: t,
                            d: out,
                            a: R(sum),
                            b,
                        },
                        tail @ ..,
                    ] = rest
                    else {
                        return None;
                    };
                    if *t != acc
                        || *b != wide
                        || *sum == i
                        || wide == R(*sum)
                        || !match tail {
                            [] => out == sum,
                            [Set { d, s }] => d == sum && *s == R(*out),
                            _ => false,
                        }
                    {
                        return None;
                    }
                    carried.push(*sum);
                    if acc == Ty::F(64) {
                        // Pass the initial accumulator to keep every rounding in order.
                        result.push(*sum);
                    } else {
                        let R(tmp) = wide else { return None };
                        result.push(tmp);
                        after.insert(
                            0,
                            Bin {
                                op: Add,
                                ty: U,
                                d: *sum,
                                a: R(*sum),
                                b: wide,
                            },
                        );
                    }
                    match cmp {
                        None => lanes(
                            ty,
                            Action::Sum,
                            base,
                            n,
                            if acc == U { K(0) } else { R(*sum) },
                        )?,
                        Some((Eq, key)) => lanes(ty, Action::Count, base, n, key)?,
                        Some((op, key)) if ty == Ty::U(8) => {
                            let mode = match op {
                                Lt => 0,
                                Le => 1,
                                Ge => 2,
                                Gt => 3,
                                Ne => 4,
                                _ => return None,
                            };
                            (Host::Vector("host_compare8"), vec![base, n, key, K(mode)])
                        }
                        _ => return None,
                    }
                }
                _ => return None,
            }
        };
        let initial =
            matches!(h, Host::Vector("host_f32" | "host_f64")) && args[3] == K(Action::Sum as u64);
        if ops[start..end].iter().filter_map(super::pure).any(|r| {
            args.iter()
                .enumerate()
                .any(|(j, a)| *a == R(r) && !(initial && j == 2))
        }) || !self.closed(&ops[start..=end], &carried)
        {
            return None;
        }
        ops[start] = kernel(h, &args, &result);
        ops[start + 1..=end].fill(Set { d: i, s: R(i) });
        for (dst, op) in ops[start + 1..=end].iter_mut().zip(after) {
            *dst = op;
        }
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

    let safe = facts.ranges(ops);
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
            if facts.edges[end - 1] == 0
                && ((safe[end] && facts.popcounts(ops, start, end, i, n).is_some())
                    || facts.axpy(ops, start, end, i, n).is_some()
                    || (facts.starts_at_zero(ops, start, end, i, n).is_some()
                        && facts.weighted(ops, start, end, i, n).is_some()))
            {
                continue;
            }
            facts.linear(ops, start, end, i, n);
        } else if facts.edges[end - 1] == 0 {
            facts.stride(ops, start, end, i, n);
        }
    }
    facts.flags(ops, threaded);
    for (op, proved) in ops.iter_mut().zip(safe) {
        if proved && let Guard { a: R(r), .. } = *op {
            *op = Set { d: r, s: R(r) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        program::{Goal, compile},
        syntax,
    };

    fn has(src: &str, check: impl Fn(&Op) -> bool) -> bool {
        let nodes = syntax::parse(src).unwrap();
        let p = compile(&nodes, Goal::Run(false), None, None).unwrap();
        let mut m = p.module.unwrap().ok().unwrap();
        crate::ir::opt::optimize(&mut m);
        m.funcs.into_iter().any(|mut f| {
            rewrite(&mut f.ops, m.regs.len(), |r| r as usize, false);
            f.ops.iter().any(&check)
        })
    }

    fn uses(src: &str, kernel: Host) -> bool {
        has(src, |o| matches!(o,Op::Host{h,..} if *h==kernel))
    }

    #[test]
    fn nested_bounds() {
        let guard = |o: &Op| matches!(o, Guard { op: Lt, .. });
        assert!(!has(include_str!("../../bench/held/blur.larp"), guard));
        assert!(has(
            "(buf a u8 256) (for y 0 16 (for x 0 16 (print (get a (+ (* y 16) x 1)))))",
            guard
        ));
        assert!(has(
            "(buf a u8 256) (for y 0 16 (for x 0 16 (print (get a (- (+ (* y 16) x) 1)))))",
            guard
        ));
    }

    #[test]
    fn popcounts() {
        let h = Host::Vector("host_popcounts");
        assert!(uses(include_str!("../../bench/held/bits.larp"), h));
        assert!(uses("(buf a u64 257) (print (sum x a (popcnt x)))", h));
        assert!(!uses(
            "(buf a u64 257) (print (sum i 1 257 (popcnt (^ (get a i) (get a (- i 2))))))",
            h
        ));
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
    fn wide() {
        for ty in ["u32", "u64", "f32", "f64"] {
            let h = Host::Vector(match ty {
                "u32" => "host_u32",
                "u64" => "host_u64",
                "f32" => "host_f32",
                _ => "host_f64",
            });
            for body in [
                "(map x a (+ x 1)) (print (get a 4))",
                "(print (sum a))",
                "(print (count_eq a 1))",
                "(print (find_eq a 1))",
            ] {
                assert!(
                    uses(&format!("(buf a {ty} 1025) (put a 4 1) {body}"), h),
                    "{ty} {body}"
                );
            }
            assert!(!uses(
                &format!("(buf a {ty} 256) (for i 0 257 (put a i 1)) (print (sum i 0 5 i))"),
                h
            ));
        }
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
