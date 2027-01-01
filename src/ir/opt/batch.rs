use super::*;
use Bin::*;

const LANES: u64 = 4;
const RETRY: u32 = u32::MAX;

// In a sum of independent scalar calls, interleave the inner loops.
// Commit only complete batches. On any failed guard retry the original
// calls in order, even if a different lane would have trapped first.
pub(super) fn batch(m: &mut Module) {
    let mut map = Vec::new();
    let mut budget = 4096;
    for i in 0..m.funcs.len() {
        let ops = &m.funcs[i].ops;
        for k in 0..ops.len().saturating_sub(4) {
            let [
                Op::Call { f, args, d },
                Op::Bin {
                    op: Add,
                    ty: U64,
                    a: R(sum),
                    b: R(v),
                    d: tmp,
                },
                Op::Set { d: acc, s: R(r) },
                Op::Bin {
                    op: Add,
                    ty: U64,
                    d: index,
                    a: R(x),
                    b: K(1),
                },
                Op::Branch {
                    op: Lt,
                    ty: U64,
                    a: R(y),
                    b: K(end),
                    when: true,
                    to,
                },
            ] = &ops[k..k + 5]
            else {
                continue;
            };
            if *to as usize != k
                || args.as_ref() != [R(*index)]
                || d.as_ref() != [*v]
                || sum != acc
                || tmp != r
                || x != index
                || y != index
                || sum == index
                || [sum, index].contains(&v)
                || tmp == index
                || *end < 2 * LANES
            {
                continue;
            }
            let body = &m.funcs[*f as usize];
            if body.ops.len() > 32 || body.ops.len() * LANES as usize > budget {
                continue;
            }
            let Some(fun) = scalar(body) else { continue };
            let mut out = vec![Op::Branch {
                op: Ge,
                ty: U64,
                a: R(*index),
                b: K(end - LANES),
                when: true,
                to: RETRY,
            }];
            let mut loops = Vec::new();
            let mut values = Vec::new();
            for j in 0..LANES {
                let arg = m.regs.len() as Reg;
                m.regs.push(U64);
                out.push(Op::Bin {
                    op: Add,
                    ty: U64,
                    d: arg,
                    a: R(*index),
                    b: K(j),
                });
                let mut lane = Vec::new();
                expand(&fun, &[R(arg)], &[*v], &mut m.regs, &mut map, &mut lane);
                let Some(Op::Set { s, .. }) = lane.pop() else {
                    unreachable!()
                };
                values.push(s);
                let mut inner = lane.split_off(1 + head(&fun));
                append(&mut out, &mut lane);
                inner.pop();
                loops.push(inner);
            }
            // The first lane still running starts the next pass. Finished
            // lanes cannot restart, so skip the whole inactive prefix.
            let mut resume = Vec::new();
            for mut inner in loops {
                for op in &mut inner {
                    if let Some(t) = target(op) {
                        *t -= head(&fun) as u32 + 1;
                    }
                }
                *target(&mut inner[0]).unwrap() = inner.len() as u32;
                let mut test = inner[0].clone();
                if let Op::Branch { when, to, .. } = &mut test {
                    *when = !*when;
                    *to = out.len() as u32 + 1;
                }
                resume.push(test);
                append(&mut out, &mut inner);
            }
            out.extend(resume);
            for s in values {
                out.push(Op::Bin {
                    op: Add,
                    ty: U64,
                    d: *sum,
                    a: R(*sum),
                    b: s,
                });
            }
            out.push(Op::Bin {
                op: Add,
                ty: U64,
                d: *index,
                a: R(*index),
                b: K(LANES),
            });
            out.push(Op::Jump { to: 0 });
            let n = out.len() as u32;
            for op in &mut out {
                if let Some(t) = target(op) {
                    *t = k as u32 + if *t == RETRY { n } else { *t };
                }
            }
            let ops = &mut m.funcs[i].ops;
            for op in &mut *ops {
                if let Some(t) = target(op)
                    && *t as usize >= k
                {
                    *t += n;
                }
            }
            ops.splice(k..k, out);
            budget = budget.saturating_sub(n as usize);
            break;
        }
    }
}

fn append(out: &mut Vec<Op>, ops: &mut Vec<Op>) {
    for op in &mut *ops {
        if let Some(t) = target(op) {
            *t += out.len() as u32;
        }
        match *op {
            Op::Guard {
                op: cmp, ty, a, b, ..
            } => {
                *op = Op::Branch {
                    op: cmp,
                    ty,
                    a,
                    b,
                    when: false,
                    to: RETRY,
                }
            }
            Op::Trap { .. } => *op = Op::Jump { to: RETRY },
            _ => {}
        }
    }
    out.append(ops);
}

fn head(f: &Func) -> usize {
    let Op::Branch { to, .. } = f.ops[f.ops.len() - 2] else {
        unreachable!()
    };
    to as usize - 1
}

fn scalar(f: &Func) -> Option<Func> {
    let [.., Op::Branch { to, .. }, Op::Ret { .. }] = &f.ops[..] else {
        return None;
    };
    let end = f.ops.len() - 2;
    if *to == 0 || *to as usize >= end {
        return None;
    }
    let h = head(f);
    let mut f = f.clone();
    let mut labels = vec![false; f.ops.len()];
    for (i, o) in f.ops[..end].iter_mut().enumerate() {
        match o {
            Op::Branch { to, .. } | Op::Jump { to } => {
                let t = *to as usize;
                if t <= i || (i < h && t > h) || (i > h && t > end) {
                    return None;
                }
                labels[t] = true;
            }
            Op::Set { .. }
            | Op::Un { .. }
            | Op::Bin { .. }
            | Op::Guard { .. }
            | Op::Trap { .. } => {}
            _ => return None,
        }
    }
    // Both tests must compare the same loop variable. Look through
    // copies left by propagation, stopping at any intervening label.
    let test = |at: usize| {
        let mut written = Vec::new();
        let Op::Branch {
            op,
            ty,
            a: R(mut r),
            b: K(b),
            when,
            to,
        } = f.ops[at]
        else {
            return None;
        };
        for i in (0..at).rev() {
            if labels[i + 1] {
                break;
            }
            match f.ops[i] {
                Op::Set { d, s: R(x) } if x == r && !written.contains(&d) => {
                    r = d;
                    break;
                }
                Op::Set { d, .. } | Op::Bin { d, .. } | Op::Un { d, .. } if d != r => {
                    written.push(d)
                }
                _ => break,
            }
        }
        Some((op, ty, r, b, when, to))
    };
    let (op, ty, r, b, when, to) = test(h)?;
    if to as usize != end + 1 || test(end)? != (op, ty, r, b, !when, h as u32 + 1) {
        return None;
    }
    if let Op::Branch { a, .. } = &mut f.ops[h] {
        *a = R(r);
    }
    Some(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        program::{Goal, compile},
        syntax,
    };

    #[test]
    fn interleave_and_retry_in_order() {
        for check in ["", "(assert (!= x 3)) (assert (!= i 10))"] {
            let src = format!(
                "(fn digits ((i u64)) u64 (!)
                (var x i) (var n 0)
                (while (> x 0) {check} (set x (/ x 3)) (+= n 1)) n)
                (fn main () i32 (! out)
                (print 17) (var total 0)
                (for i 9 32 (+= total (digits i))) (print total) 0)"
            );
            let nodes = syntax::parse(&src).unwrap();
            let p = compile(&nodes, Goal::Run(false), None, None).unwrap();
            let mut m = p.module.unwrap().ok().unwrap();
            let run = |m: &Module| eval::run(m, m.entry, &[], &[], &eval::Limits::default());
            let expected = run(&m);
            optimize(&mut m);
            let f = &m.funcs[m.entry as usize];
            // Each lane can lead the next pass, even after its neighbors finish.
            let back = f
                .ops
                .iter()
                .enumerate()
                .filter(|(i, op)| matches!(op, Op::Branch { to, .. } if (*to as usize) < *i));
            assert_eq!(back.count(), LANES as usize + 1); // including the scalar tail
            assert!(f.ops.iter().any(|o| matches!(
                o,
                Op::Bin {
                    op: Add,
                    b: K(LANES),
                    ..
                }
            )));
            let got = run(&m);
            assert_eq!(
                (got.end, got.out, got.err),
                (expected.end, expected.out, expected.err)
            );
        }
    }
}
