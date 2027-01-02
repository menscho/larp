//! Native-only rewrites of the checked register program.
use super::*;
use Src::{K, R};
mod batch;
mod blend;
mod bounds;
mod count;
mod hoist;
mod loops;
mod reuse;
mod select;
mod signs;
mod simplify;
mod thread;

pub fn optimize(m: &mut Module) {
    inline(m);
    check(m);
    signs::signs(m);
    check(m);
    simplify::simplify(m);
    check(m);
    // The second round finds what the first one brought together.
    for _ in 0..2 {
        if !thread::thread(m) {
            break;
        }
        check(m);
        simplify::simplify(m);
        check(m);
    }
    // Each round moves code out of one more loop.
    for _ in 0..4 {
        if !m.objects || !hoist::hoist(m) {
            break;
        }
        check(m);
        simplify::simplify(m);
        check(m);
    }
    count::count(m);
    check(m);
    bounds::bounds(m);
    check(m);
    loops::loops(m);
    check(m);
    simplify::simplify(m);
    check(m);
    batch::batch(m);
    check(m);
    blend::blend(m);
    check(m);
}

fn inputs(op: &mut Op, mut visit: impl FnMut(&mut Src)) {
    match op {
        Op::Set { s, .. } | Op::Exit { v: s } | Op::Un { a: s, .. } | Op::Cast { a: s, .. } => {
            visit(s)
        }
        Op::Bin { a, b, .. }
        | Op::Guard { a, b, .. }
        | Op::Branch { a, b, .. }
        | Op::Load { base: a, i: b, .. } => {
            visit(a);
            visit(b);
        }
        Op::Store { base, i, v, .. } => {
            visit(base);
            visit(i);
            visit(v);
        }
        Op::Call { args, .. } | Op::Host { args, .. } | Op::Ret { v: args } => {
            args.iter_mut().for_each(visit)
        }
        Op::Addr { .. } | Op::Trap { .. } | Op::Jump { .. } => {}
    }
}

fn outputs(op: &mut Op) -> &mut [Reg] {
    match op {
        Op::Set { d, .. }
        | Op::Bin { d, .. }
        | Op::Un { d, .. }
        | Op::Cast { d, .. }
        | Op::Load { d, .. }
        | Op::Addr { d, .. } => std::slice::from_mut(d),
        Op::Call { d, .. } | Op::Host { d, .. } => d,
        _ => &mut [],
    }
}

fn target(op: &mut Op) -> Option<&mut u32> {
    match op {
        Op::Branch { to, .. } | Op::Jump { to } => Some(to),
        _ => None,
    }
}

fn check(_m: &mut Module) {
    #[cfg(debug_assertions)]
    {
        let m = _m;
        let params: Vec<_> = m.funcs.iter().map(|f| f.params.len()).collect();
        let valid = |r: Reg| assert!((r as usize) < m.regs.len());
        for f in &mut m.funcs {
            f.params.iter().copied().for_each(valid);
            let n = f.ops.len();
            for op in &mut f.ops {
                if let Some(t) = target(op) {
                    assert!((*t as usize) < n);
                }
                if let Op::Call { args, f, .. } = op {
                    assert_eq!(args.len(), params[*f as usize]);
                }
                inputs(op, |s| {
                    if let R(r) = s {
                        valid(*r)
                    }
                });
                outputs(op).iter().copied().for_each(valid);
            }
        }
    }
}

// Peel leaves. A cycle (and any caller still depending on it) never becomes a leaf.
fn inline(m: &mut Module) {
    let n = m.funcs.len();
    let mut callers = vec![Vec::new(); n];
    let mut left = vec![0; n];
    let mut ready = Vec::new();
    for (i, f) in m.funcs.iter().enumerate() {
        for op in &f.ops {
            if let Op::Call { f, .. } = op {
                callers[*f as usize].push(i);
                left[i] += 1;
            }
        }
        if left[i] == 0 {
            ready.push(i);
        }
    }
    let mut eligible = vec![false; n];
    let mut scalar_loop = vec![false; n];
    let mut map = Vec::new();
    let mut budget = 32_768;
    // After peeling, inline leaves into the remaining callers as well,
    // without expanding calls along a cycle.
    let mut blocked = 0..n;
    while let Some(i) = ready.pop().or_else(|| blocked.find(|&i| left[i] != 0)) {
        if !m.funcs[i].ops.is_empty() && m.funcs[i].ops.len() < 4096 {
            let mut out = Vec::new();
            let mut offsets = Vec::new();
            let mut fix = Vec::new();
            for op in std::mem::take(&mut m.funcs[i].ops) {
                offsets.push(out.len() as u32);
                if let Op::Call { f, args, d } = &op
                    && eligible[*f as usize]
                    && (!scalar_loop[*f as usize] || args.iter().any(|s| matches!(s, K(_))))
                {
                    let body = &m.funcs[*f as usize];
                    let cost = body.ops.len() + args.len() + d.len();
                    if cost <= budget && out.len() + cost <= 4096 {
                        expand(body, args, d, &mut m.regs, &mut map, &mut out);
                        budget =
                            budget.saturating_sub(out.len() - *offsets.last().unwrap() as usize);
                        continue;
                    }
                }
                if matches!(op, Op::Branch { .. } | Op::Jump { .. }) {
                    fix.push(out.len());
                }
                out.push(op);
            }
            for k in fix {
                let t = target(&mut out[k]).unwrap();
                *t = offsets[*t as usize];
            }
            // Without a constant argument or buffer accesses, a loop gains
            // little from inlining and keeps the caller's registers live.
            scalar_loop[i] =
                out.iter().enumerate().any(
                    |(k, op)| matches!(op,Op::Branch{to,..}|Op::Jump{to} if (*to as usize)<=k),
                ) && !out
                    .iter()
                    .any(|op| matches!(op, Op::Load { .. } | Op::Store { .. } | Op::Host { .. }));
            m.funcs[i].ops = out;
            eligible[i] = left[i] == 0
                && !m.funcs[i].rare
                && m.funcs[i].ops.len() <= if callers[i].len() == 1 { 1024 } else { 192 };
        }
        if left[i] != 0 {
            continue;
        }
        for &j in &callers[i] {
            left[j] -= 1;
            if left[j] == 0 {
                ready.push(j);
            }
        }
    }
}

fn expand(
    body: &Func,
    args: &[Src],
    d: &[Reg],
    regs: &mut Vec<Ty>,
    map: &mut Vec<Reg>,
    out: &mut Vec<Op>,
) {
    let first = regs.len() as Reg;
    map.resize(regs.len(), 0);
    let mut rename = |r: Reg| {
        let dest = &mut map[r as usize];
        if *dest < first {
            *dest = regs.len() as Reg;
            regs.push(regs[r as usize]);
        }
        *dest
    };
    for (&p, &s) in body.params.iter().zip(args) {
        out.push(Op::Set { d: rename(p), s });
    }
    let mut offsets = Vec::new();
    let start = out.len();
    for (k, mut op) in body.ops.iter().cloned().enumerate() {
        offsets.push(out.len() as u32);
        inputs(&mut op, |s| {
            if let R(r) = s {
                *r = rename(*r)
            }
        });
        for r in outputs(&mut op) {
            *r = rename(*r);
        }
        if let Op::Ret { v } = op {
            for (&d, s) in d.iter().zip(v) {
                out.push(Op::Set { d, s });
            }
            if k + 1 < body.ops.len() {
                out.push(Op::Jump {
                    to: body.ops.len() as u32,
                });
            }
        } else {
            out.push(op);
        }
    }
    offsets.push(out.len() as u32);
    for op in &mut out[start..] {
        if let Some(t) = target(op) {
            *t = offsets[*t as usize];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn specialize_scalar_loops_only_for_constants() {
        let call = |s| Op::Call {
            f: 0,
            args: Box::new([s]),
            d: Box::new([]),
        };
        let ret = Op::Ret { v: Box::new([]) };
        let mut m = Module {
            regs: vec![U64; 2],
            entry: 1,
            funcs: vec![
                Func {
                    params: vec![0],
                    ops: vec![
                        Op::Bin {
                            op: Bin::Sub,
                            ty: U64,
                            d: 0,
                            a: R(0),
                            b: K(1),
                        },
                        Op::Branch {
                            op: Bin::Ne,
                            ty: U64,
                            a: R(0),
                            b: K(0),
                            when: true,
                            to: 0,
                        },
                        ret.clone(),
                    ],
                    ..Func::default()
                },
                Func {
                    params: vec![1],
                    ops: vec![call(R(1)), call(K(5)), ret],
                    ..Func::default()
                },
            ],
            ..Module::default()
        };
        inline(&mut m);
        assert!(matches!(m.funcs[1].ops[0], Op::Call { .. }));
        assert!(matches!(m.funcs[1].ops[1], Op::Set { s: K(5), .. }));
    }
    #[test]
    fn inline_returns_and_keep_cycles() {
        let call = |f| Op::Call {
            f,
            args: Box::new([K(7)]),
            d: Box::new([1]),
        };
        let ret = |s| Op::Ret { v: Box::new([s]) };
        let mut m = Module {
            regs: vec![U64; 3],
            funcs: vec![
                Func {
                    params: vec![0],
                    ops: vec![
                        Op::Branch {
                            op: Bin::Eq,
                            ty: U64,
                            a: R(0),
                            b: K(0),
                            when: true,
                            to: 2,
                        },
                        ret(R(0)),
                        ret(K(0)),
                    ],
                    ..Func::default()
                },
                Func {
                    params: vec![2],
                    ops: vec![call(1), call(0), ret(R(1))],
                    ..Func::default()
                },
                Func {
                    ops: vec![call(0), ret(R(1))],
                    ..Func::default()
                },
            ],
            entry: 2,
            ..Module::default()
        };
        let mut rare = m.clone();
        rare.funcs[0].rare = true;
        inline(&mut rare);
        assert!(matches!(rare.funcs[2].ops[0], Op::Call { .. }));
        inline(&mut m);
        assert!(matches!(m.funcs[1].ops[0], Op::Call { .. }));
        assert!(matches!(m.funcs[1].ops[1], Op::Set { .. }));
        assert!(matches!(m.funcs[2].ops[0], Op::Set { d: 3, .. }));
        assert!(matches!(m.funcs[2].ops[1], Op::Branch { to: 4, .. }));
        assert!(matches!(m.funcs[2].ops[3], Op::Jump { to: 5 }));
    }
}
