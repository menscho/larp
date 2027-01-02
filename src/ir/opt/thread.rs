use super::*;
use Bin::{Eq, Ne};

const BOOL: Ty = Ty::Bool;

// Whether a register is zero when a branch on it jumps, and which one.
fn tests(op: &Op) -> Option<(Reg, bool, bool, u32)> {
    match *op {
        Op::Branch {
            op: op @ (Eq | Ne),
            ty: BOOL,
            a: R(r),
            b: K(0),
            when,
            to,
        } => Some((r, op == Eq, when, to)),
        _ => None,
    }
}

// Which truth values are read later, for each place where a path can arrive.
struct Live {
    blocks: Vec<usize>,
    words: usize,
    bits: Vec<u64>,
}
impl Live {
    fn new(ops: &mut [Op], regs: &[Ty], names: &mut [u32]) -> Self {
        let n = ops.len();
        let mut heads = vec![false; n + 1];
        heads[0] = true;
        let mut count = 0;
        for (i, op) in ops.iter_mut().enumerate() {
            if let Some(t) = target(op) {
                heads[*t as usize] = true;
                heads[i + 1] = true;
            }
            for r in outputs(op) {
                if regs[*r as usize] == BOOL {
                    names[*r as usize] = count;
                    count += 1;
                }
            }
        }
        let mut blocks = vec![usize::MAX; n + 1];
        let mut starts = Vec::new();
        for i in (0..n).filter(|i| heads[*i]) {
            blocks[i] = starts.len();
            starts.push(i);
        }
        let words = (count as usize).div_ceil(64);
        let mut bits = vec![0; words * starts.len()];
        let mut now = vec![0; words];
        let mut changed = words != 0;
        while changed {
            changed = false;
            for (b, start) in starts.iter().enumerate().rev() {
                let end = starts.get(b + 1).copied().unwrap_or(n);
                let from = |at: usize| words * blocks[at]..words * (blocks[at] + 1);
                now.fill(0);
                if end < n && !stops(&ops[end - 1]) {
                    now.copy_from_slice(&bits[from(end)]);
                }
                for op in ops[*start..end].iter_mut().rev() {
                    if let Some(t) = target(op) {
                        let more = &bits[from(*t as usize)];
                        now.iter_mut().zip(more).for_each(|(a, b)| *a |= b);
                    }
                    let place = |r: Reg| {
                        let k = names[r as usize] as usize;
                        (regs[r as usize] == BOOL && k < 64 * words).then_some((k / 64, k % 64))
                    };
                    for (w, k) in outputs(op).iter().filter_map(|r| place(*r)) {
                        now[w] &= !(1 << k);
                    }
                    inputs(op, |s| {
                        if let R(r) = *s
                            && let Some((w, k)) = place(r)
                        {
                            now[w] |= 1 << k;
                        }
                    });
                }
                let old = &mut bits[from(*start)];
                if *old != now {
                    old.copy_from_slice(&now);
                    changed = true;
                }
            }
        }
        Self {
            blocks,
            words,
            bits,
        }
    }
    fn at(&self, at: usize, r: Reg, names: &[u32]) -> bool {
        let k = names[r as usize] as usize;
        let b = self.blocks[at];
        b == usize::MAX
            || k >= 64 * self.words
            || self.bits[self.words * b + k / 64] >> (k % 64) & 1 != 0
    }
}
fn joins(ops: &mut [Op]) -> Vec<bool> {
    let mut joins = vec![false; ops.len() + 1];
    for op in ops {
        if let Some(t) = target(op) {
            joins[*t as usize] = true;
        }
    }
    joins
}
fn stops(op: &Op) -> bool {
    matches!(
        op,
        Op::Jump { .. } | Op::Ret { .. } | Op::Exit { .. } | Op::Trap { .. }
    )
}

// The values that a jump takes along: what its own test and the ones before
// show, and what was stored on the way.
fn carried(ops: &mut [Op], joins: &[bool], i: usize) -> Vec<(Reg, bool)> {
    let mut known: Vec<(Reg, bool)> = Vec::new();
    known.extend(tests(&ops[i]).map(|(r, zero, when, _)| (r, zero != when)));
    let mut written: Vec<Reg> = Vec::new();
    for k in (i.saturating_sub(8)..i).rev() {
        if joins[k + 1] || stops(&ops[k]) {
            break;
        }
        let value = |r: Reg| known.iter().find(|v| v.0 == r).map(|v| v.1);
        let fact = match ops[k] {
            Op::Set { d, s: K(k) } => Some((d, k != 0)),
            Op::Set { d, s: R(x) } if !written.contains(&x) => value(x).map(|v| (d, v)),
            _ => tests(&ops[k]).map(|(r, zero, when, _)| (r, zero == when)),
        };
        if let Some((r, v)) = fact
            && !written.contains(&r)
        {
            known.push((r, v));
        }
        written.extend_from_slice(outputs(&mut ops[k]));
    }
    known
}

// A condition that is stored and tested again at the place where its paths
// meet: each path that knows the value goes on to where the test leads, and a
// comparison that only its own branch reads becomes that branch.
pub(super) fn thread(m: &mut Module) -> bool {
    let mut names = vec![u32::MAX; m.regs.len()];
    let mut changed = false;
    for f in &mut m.funcs {
        let ops = &mut f.ops;
        if !ops.iter().any(|op| tests(op).is_some()) {
            continue;
        }
        let live = Live::new(ops, &m.regs, &mut names);
        let dead = |at: usize, r: Reg| m.regs[r as usize] == BOOL && !live.at(at, r, &names);
        let mut heads = joins(ops);
        for i in 0..ops.len() {
            let (Op::Jump { to } | Op::Branch { to, .. }) = ops[i] else {
                continue;
            };
            if to as usize <= i {
                continue;
            }
            let mut known = carried(ops, &heads, i);
            let mut skipped = Vec::new();
            let (mut at, mut best) = (to as usize, to as usize);
            for _ in 0..12 {
                let value = |r| known.iter().rev().find(|v| v.0 == r).map(|v| v.1);
                match ops[at] {
                    // Backward jumps belong to loops.
                    Op::Jump { to } if to as usize > at => at = to as usize,
                    Op::Set { d, s } => {
                        let v = match s {
                            K(k) => Some(k != 0),
                            R(r) => value(r),
                        };
                        let Some(v) = v else { break };
                        known.push((d, v));
                        skipped.push(d);
                        at += 1;
                        continue;
                    }
                    _ => {
                        let Some((r, zero, when, to)) = tests(&ops[at]) else {
                            break;
                        };
                        let Some(v) = value(r) else { break };
                        let next = if (zero != v) == when {
                            to as usize
                        } else {
                            at + 1
                        };
                        if next <= at {
                            break;
                        }
                        at = next;
                    }
                }
                if skipped.iter().all(|r| dead(at, *r)) {
                    best = at;
                }
            }
            if best != to as usize {
                *target(&mut ops[i]).unwrap() = best as u32;
                changed = true;
            }
        }
        let mut keep = vec![true; ops.len()];
        heads = joins(ops);
        for i in 1..ops.len() {
            let Some((r, zero, when, to)) = tests(&ops[i]) else {
                continue;
            };
            let mut k = i;
            while k > 0
                && !heads[k]
                && matches!(ops[k - 1], Op::Set { d, s } if s == R(r)
                    && dead(i + 1, d) && dead(to as usize, d))
            {
                k -= 1;
            }
            if k == 0 || heads[k] || !dead(i + 1, r) || !dead(to as usize, r) {
                continue;
            }
            let Op::Bin { op, ty, d, a, b } = ops[k - 1] else {
                continue;
            };
            let kept = |s| {
                !ops[k..i]
                    .iter()
                    .any(|o| matches!(o, Op::Set { d, .. } if s == R(*d)))
            };
            if d != r || !op.compares() || !kept(a) || !kept(b) {
                continue;
            }
            ops[i] = Op::Branch {
                op,
                ty,
                a,
                b,
                when: when != zero,
                to,
            };
            keep[k - 1..i].fill(false);
            changed = true;
        }
        simplify::compact(ops, &keep);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stored_condition_becomes_branches() {
        let compare = |op, k| Op::Bin {
            op,
            ty: U64,
            d: 1,
            a: R(0),
            b: K(k),
        };
        let test = |op, to| Op::Branch {
            op,
            ty: BOOL,
            a: R(1),
            b: K(0),
            when: true,
            to,
        };
        // x == 32 or (x >= 9 and x <= 13)
        let mut m = Module {
            regs: vec![U64, BOOL],
            funcs: vec![Func {
                params: vec![0],
                ops: vec![
                    compare(Eq, 32),
                    test(Ne, 5),
                    compare(Bin::Ge, 9),
                    test(Eq, 5),
                    compare(Bin::Le, 13),
                    test(Eq, 7),
                    Op::Exit { v: K(1) },
                    Op::Exit { v: K(0) },
                ],
                ..Func::default()
            }],
            ..Module::default()
        };
        thread(&mut m);
        let ops = &m.funcs[0].ops;
        assert_eq!(ops.len(), 5);
        let ends: Vec<_> = ops[..3]
            .iter()
            .map(|op| match op {
                Op::Branch { op, when, to, .. } => (*op, *when, *to),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            ends,
            [(Eq, true, 3), (Bin::Ge, false, 4), (Bin::Le, false, 4)]
        );
    }
}
