use super::select::inverse;
use super::*;
use Bin::*;

const I64: Ty = Ty::I(64);

fn whole(ty: Ty) -> bool {
    matches!(ty, Ty::I(64) | Ty::U(64))
}

// The comparisons that hold before an operation, nearest first. They end
// where another path can arrive or where one of the registers changes.
fn holds<'a>(
    ops: &'a [Op],
    heads: &'a [bool],
    at: usize,
    args: [Src; 2],
) -> impl Iterator<Item = (Bin, Ty, Src, Src)> + 'a {
    let near = (at.saturating_sub(8)..at).rev();
    near.take_while(move |k| {
        let mut open = !heads[k + 1]
            && !matches!(
                ops[*k],
                Op::Jump { .. } | Op::Ret { .. } | Op::Exit { .. } | Op::Trap { .. }
            );
        crate::ir::writes(&ops[*k], |r| open &= !args.contains(&R(r)));
        open
    })
    .filter_map(move |k| match ops[k] {
        Op::Guard { op, ty, a, b, .. } => Some((op, ty, a, b)),
        Op::Branch {
            op, ty, a, b, when, ..
        } if !ty.float() && (!when || op as u8 <= Ge as u8) => {
            Some((if when { inverse(op) } else { op }, ty, a, b))
        }
        _ => None,
    })
}

struct Facts {
    /// Registers that never hold a negative number, for all writes together.
    known: Vec<bool>,
    returns: Vec<Vec<bool>>,
}
impl Facts {
    fn of(&self, s: Src) -> bool {
        match s {
            K(k) => k as i64 >= 0,
            R(r) => self.known[r as usize],
        }
    }
    // Whether a comparison just before shows that a register is not negative.
    fn tested(&self, ops: &[Op], heads: &[bool], at: usize, s: Src) -> bool {
        holds(ops, heads, at, [s, s]).any(|(op, ty, a, b)| {
            a == s
                && match (op, b) {
                    (Gt, K(k)) => ty == I64 && k as i64 >= -1,
                    (Ge | Eq, _) => ty == I64 && self.of(b),
                    (Lt | Le, _) => ty == U64 && self.of(b),
                    _ => false,
                }
        })
    }
    fn result(&self, ops: &[Op], heads: &[bool], at: usize) -> bool {
        match ops[at] {
            Op::Set { s, .. } => self.of(s) || self.tested(ops, heads, at, s),
            Op::Load { ty, .. } => matches!(ty, Ty::U(8 | 16 | 32) | Ty::Bool),
            Op::Addr { .. } => true,
            Op::Un { op, .. } => {
                matches!(op, Un::Popcnt | Un::Clz | Un::Ctz | Un::Natural)
            }
            Op::Cast { from, to, a, .. } => match (from, to) {
                (Ty::F(_), _) | (_, Ty::F(_) | Ty::I(8 | 16 | 32)) => false,
                (_, Ty::U(8 | 16 | 32) | Ty::Bool) => true,
                _ => self.of(a),
            },
            Op::Bin { op, ty, a, b, .. } if whole(ty) => {
                let (x, y) = (self.of(a), self.of(b));
                let signed = ty == I64;
                let mut before = holds(ops, heads, at, [a, b]);
                match op {
                    Add => {
                        x && y
                            && before.any(|(op, t, p, q)| {
                                (op, p, q) == (Adds, a, b)
                                    || op == Lt && p == a && b == K(1) && (t == I64 || self.of(q))
                            })
                    }
                    Sub => {
                        x && y
                            && before.any(|(op, _, p, q)| {
                                matches!(op, Ge | Gt) && (p, q) == (a, b)
                                    || matches!(op, Le | Lt) && (p, q) == (b, a)
                            })
                    }
                    Mul => x && y && before.any(|(op, _, p, q)| (op, p, q) == (Muls, a, b)),
                    And => x || y,
                    Or | Xor => x && y,
                    Shl => false,
                    Shr => x || !signed && matches!(b, K(k) if k & 63 != 0),
                    Rem => x || !signed && y,
                    Div => x && (y || !signed),
                    Min | Max => x && y || (x || y) && (op == Max) == signed,
                    _ => true,
                }
            }
            Op::Bin { ty, .. } => matches!(ty, Ty::U(_) | Ty::Bool),
            _ => false,
        }
    }
    // The value of a comparison that the signs decide.
    fn decided(&self, op: Bin, ty: Ty, a: Src, b: Src) -> Option<bool> {
        let below = |s| matches!(s, K(k) if (k as i64) < 0);
        if ty != I64 {
            return None;
        }
        match op {
            Adds | Subs if b == K(0) => Some(true),
            Muls if b == K(1) => Some(true),
            Subs => (self.of(a) && self.of(b)).then_some(true),
            Adds | Muls => None,
            _ if below(b) && self.of(a) => Some(matches!(op, Ge | Gt | Ne)),
            _ if below(a) && self.of(b) => Some(matches!(op, Le | Lt | Ne)),
            Ge | Lt if b == K(0) && self.of(a) => Some(op == Ge),
            Le | Gt if a == K(0) && self.of(b) => Some(op == Le),
            _ => None,
        }
    }
}

// Numbers that are never negative need no test for it, and later passes know
// more about unsigned ones.
pub(super) fn signs(m: &mut Module) {
    let mut facts = Facts {
        known: vec![true; m.regs.len()],
        returns: m
            .funcs
            .iter()
            .map(|f| vec![true; f.returns.len()])
            .collect(),
    };
    let mut heads = Vec::new();
    let mut outside = vec![true; m.funcs.len()];
    for f in &mut m.funcs {
        let mut head = vec![false; f.ops.len() + 1];
        for op in &mut f.ops {
            if let Some(t) = target(op) {
                head[*t as usize] = true;
            }
            if let Op::Call { f, .. } = op {
                outside[*f as usize] = false;
            }
        }
        heads.push(head);
    }
    outside[m.entry as usize] = true;
    for op in m.funcs.iter().flat_map(|f| &f.ops) {
        if let Op::Host {
            h: Host::Parts(f), ..
        } = op
        {
            outside[*f as usize] = true;
        }
    }
    for (f, outside) in m.funcs.iter().zip(outside) {
        for r in &f.params {
            facts.known[*r as usize] = !outside;
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        let mut drop = |known: &mut bool, yes: bool| {
            changed |= *known && !yes;
            *known &= yes;
        };
        for (i, f) in m.funcs.iter().enumerate() {
            for (k, op) in f.ops.iter().enumerate() {
                match op {
                    Op::Call { f, args, d } => {
                        for (r, s) in m.funcs[*f as usize].params.iter().zip(args) {
                            let yes = facts.of(*s);
                            drop(&mut facts.known[*r as usize], yes);
                        }
                        for (j, r) in d.iter().enumerate() {
                            let yes = facts.returns[*f as usize][j];
                            drop(&mut facts.known[*r as usize], yes);
                        }
                    }
                    Op::Ret { v } => {
                        for (j, s) in v.iter().enumerate() {
                            let yes = facts.of(*s);
                            drop(&mut facts.returns[i][j], yes);
                        }
                    }
                    Op::Host { d, .. } => {
                        for r in d {
                            drop(&mut facts.known[*r as usize], false);
                        }
                    }
                    _ => crate::ir::writes(op, |r| {
                        if facts.known[r as usize] {
                            let yes = facts.result(&f.ops, &heads[i], k);
                            drop(&mut facts.known[r as usize], yes);
                        }
                    }),
                }
            }
        }
    }
    for f in &mut m.funcs {
        let mut keep = vec![true; f.ops.len()];
        for (op, keep) in f.ops.iter_mut().zip(&mut keep) {
            let decided = match *op {
                Op::Bin { op, ty, a, b, .. }
                | Op::Guard { op, ty, a, b, .. }
                | Op::Branch { op, ty, a, b, .. }
                    if op.compares() =>
                {
                    facts.decided(op, ty, a, b)
                }
                _ => None,
            };
            match (&mut *op, decided) {
                (Op::Bin { d, .. }, Some(v)) => {
                    *op = Op::Set {
                        d: *d,
                        s: K(v.into()),
                    }
                }
                (
                    Op::Bin {
                        op: Shr,
                        ty: I64,
                        d,
                        a,
                        b: K(63),
                    },
                    _,
                ) if facts.of(*a) => *op = Op::Set { d: *d, s: K(0) },
                (Op::Guard { .. }, Some(true)) => *keep = false,
                (Op::Guard { trap, .. }, Some(false)) => *op = Op::Trap { trap: *trap },
                (Op::Branch { when, to, .. }, Some(v)) => {
                    if v == *when {
                        *op = Op::Jump { to: *to };
                    } else {
                        *keep = false;
                    }
                }
                (
                    Op::Un {
                        op: Un::Natural,
                        d,
                        a,
                        ..
                    },
                    _,
                ) => *op = Op::Set { d: *d, s: *a },
                (
                    Op::Bin { op, ty, a, b, .. }
                    | Op::Guard { op, ty, a, b, .. }
                    | Op::Branch { op, ty, a, b, .. },
                    _,
                ) if *ty == I64
                    && matches!(op, Lt | Le | Gt | Ge | Min | Max | Div | Rem | Shr)
                    && facts.of(*a)
                    && facts.of(*b) =>
                {
                    *ty = U64;
                }
                _ => {}
            }
        }
        simplify::compact(&mut f.ops, &keep);
    }
}
