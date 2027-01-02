use super::*;

// What a piece of code can write: the words of objects such as the address
// and the length of a list, the elements of lists, and words in storage.
const OBJECTS: u8 = 1;
const ELEMENTS: u8 = 2;
const STORAGE: u8 = 4;
const ALL: u8 = 7;

// Values that a loop can keep in registers besides short-lived ones.
const ROOM: usize = 10;

// The word in storage that holds the end of the memory in use.
const FREE: u32 = 8;

#[derive(Clone, Copy, PartialEq)]
enum Base {
    Any,
    Storage,
    /// Memory from a moment ago, which nothing older can point to.
    Fresh,
}

struct Facts {
    defs: Vec<u32>,
    bases: Vec<Base>,
    /// Registers that always hold the address of an object.
    objects: Vec<bool>,
}
impl Facts {
    fn new(m: &mut Module) -> Self {
        let n = m.regs.len();
        let (mut defs, mut bases) = (vec![0; n], vec![Base::Any; n]);
        let mut free = vec![false; n];
        for f in &mut m.funcs {
            for op in &mut f.ops {
                outputs(op).iter().for_each(|r| defs[*r as usize] += 1);
            }
            f.params.iter().for_each(|r| defs[*r as usize] += 1);
        }
        for op in m.funcs.iter().flat_map(|f| &f.ops) {
            let (d, base) = match *op {
                Op::Addr { d, at, data: false } => {
                    free[d as usize] = at == FREE && defs[d as usize] == 1;
                    (d, Base::Storage)
                }
                Op::Load {
                    d,
                    base: R(b),
                    i: K(0),
                    ..
                } if free[b as usize] => (d, Base::Fresh),
                Op::Bin {
                    op: Bin::Add,
                    d,
                    a: R(a),
                    ..
                } if bases[a as usize] == Base::Fresh => (d, Base::Fresh),
                _ => continue,
            };
            if defs[d as usize] == 1 {
                bases[d as usize] = base;
            }
        }
        let objects = Self::objects(m, &bases);
        Self {
            defs,
            bases,
            objects,
        }
    }
    fn objects(m: &mut Module, bases: &[Base]) -> Vec<bool> {
        let mut known = vec![true; m.regs.len()];
        let mut returns: Vec<_> = m
            .funcs
            .iter()
            .map(|f| vec![true; f.returns.len()])
            .collect();
        let params: Vec<_> = m.funcs.iter().map(|f| f.params.clone()).collect();
        let threads = m
            .funcs
            .iter()
            .flat_map(|f| &f.ops)
            .filter_map(|op| match op {
                Op::Host {
                    h: Host::Parts(f), ..
                } => Some(*f),
                _ => None,
            });
        for f in threads.chain([m.entry]) {
            for r in &params[f as usize] {
                known[*r as usize] = false;
            }
        }
        let mut changed = true;
        while changed {
            changed = false;
            let mut set = |known: &mut [bool], k: usize, yes: bool| {
                changed |= known[k] && !yes;
                known[k] &= yes;
            };
            for (i, f) in m.funcs.iter_mut().enumerate() {
                for op in &mut f.ops {
                    let of = |known: &[bool], s: &Src| matches!(s, R(r) if known[*r as usize]);
                    match op {
                        Op::Set { d, s } => {
                            let yes = of(&known, s);
                            set(&mut known, *d as usize, yes);
                        }
                        Op::Call { f, args, d } => {
                            for (r, s) in params[*f as usize].iter().zip(&**args) {
                                let yes = of(&known, s);
                                set(&mut known, *r as usize, yes);
                            }
                            for (j, r) in d.iter().enumerate() {
                                let yes = returns[*f as usize][j];
                                set(&mut known, *r as usize, yes);
                            }
                        }
                        Op::Ret { v } => {
                            for (j, s) in v.iter().enumerate() {
                                let yes = of(&known, s);
                                set(&mut returns[i], j, yes);
                            }
                        }
                        op => {
                            for r in outputs(op) {
                                let yes = bases[*r as usize] == Base::Fresh;
                                set(&mut known, *r as usize, yes);
                            }
                        }
                    }
                }
            }
        }
        known
    }
    fn writes(&self, op: &Op, calls: &[u8]) -> u8 {
        match op {
            Op::Store { ty, base, .. } => match base {
                R(r) if self.bases[*r as usize] == Base::Fresh => 0,
                R(r) if self.bases[*r as usize] == Base::Storage => STORAGE,
                _ if *ty == U64 => ALL,
                _ => ELEMENTS,
            },
            Op::Call { f, .. } => calls[*f as usize],
            Op::Host { h, .. } => match h {
                Host::Write | Host::PutU | Host::PutI | Host::PutB | Host::PutF(_) => 0,
                Host::PutS | Host::PutFixed | Host::Parse(_) | Host::Flush => 0,
                Host::Count8 | Host::Find8 | Host::Sum8 | Host::Equal | Host::Less => 0,
                Host::Cut | Host::Utf8 => 0,
                Host::Show(_) | Host::ShowFixed => ELEMENTS,
                _ => ALL,
            },
            _ => 0,
        }
    }
}

// Move what stays the same in a loop to the place before it, one loop in each
// call. Only for the plain form: there an object has five words at least, and
// a value that could be missing is not one of `objects`.
pub(super) fn hoist(m: &mut Module) -> bool {
    let facts = Facts::new(m);
    let mut calls = vec![0; m.funcs.len()];
    let mut changed = true;
    while changed {
        changed = false;
        for (i, f) in m.funcs.iter().enumerate() {
            let all = f.ops.iter().fold(0, |w, op| w | facts.writes(op, &calls));
            changed |= calls[i] != all;
            calls[i] = all;
        }
    }
    let mut any = false;
    let mut inside = vec![u32::MAX; m.regs.len()];
    let mut stamp = 0;
    for f in &mut m.funcs {
        let loops = regions(&mut f.ops);
        if loops.is_empty() {
            continue;
        }
        let mut inner = vec![u32::MAX; f.ops.len()];
        for (k, l) in loops.iter().enumerate().rev() {
            inner[l.0..=l.1].fill(k as u32);
        }
        let heads = heads(&mut f.ops);
        let mut keep = vec![true; f.ops.len()];
        let mut before = Vec::new();
        for (k, &(top, end)) in loops.iter().enumerate() {
            stamp += 1;
            for op in &mut f.ops[top..=end] {
                for r in outputs(op) {
                    inside[*r as usize] = stamp;
                }
            }
            let mut writes = 0;
            for op in &f.ops[top..=end] {
                writes |= match op {
                    // Memory from before the loop is not fresh for it.
                    Op::Store { base: R(r), .. }
                        if facts.bases[*r as usize] == Base::Fresh
                            && inside[*r as usize] != stamp =>
                    {
                        ALL
                    }
                    op => facts.writes(op, &calls),
                };
            }
            let found = find(
                &mut f.ops,
                &mut inside,
                |i| inner[i] == k as u32,
                &heads,
                &facts,
                (top, end, writes, stamp),
            );
            if found.is_empty() {
                continue;
            }
            let body = found
                .into_iter()
                .map(|i| {
                    keep[i] = false;
                    f.ops[i].clone()
                })
                .collect();
            before.push((top, end, body));
        }
        any |= !before.is_empty();
        insert(&mut f.ops, before, &keep);
        any |= turn(&mut f.ops);
    }
    any
}

// Loops as the range from their first to their last operation, inner ones
// first. Nothing else jumps into the middle of them.
fn regions(ops: &mut [Op]) -> Vec<(usize, usize)> {
    let mut all: Vec<(usize, usize)> = Vec::new();
    let mut jumps = Vec::new();
    for (i, op) in ops.iter_mut().enumerate() {
        if let Some(t) = target(op) {
            let t = *t as usize;
            jumps.push((i, t));
            if t <= i {
                match all.iter_mut().find(|l| l.0 == t) {
                    Some(l) => l.1 = i,
                    None => all.push((t, i)),
                }
            }
        }
    }
    let clear = |l: &(usize, usize)| {
        let within = |i: usize| (l.0..=l.1).contains(&i);
        jumps
            .iter()
            .all(|(i, t)| *t == l.0 || !within(*t) || within(*i))
    };
    all.retain(clear);
    all.sort_by_key(|l| l.1 - l.0);
    let crossed: Vec<_> = all
        .iter()
        .map(|a| {
            all.iter().any(|b| {
                a.0 < b.0 && b.0 <= a.1 && a.1 < b.1 || b.0 < a.0 && a.0 <= b.1 && b.1 < a.1
            })
        })
        .collect();
    let mut i = 0;
    all.retain(|_| {
        i += 1;
        !crossed[i - 1]
    });
    all
}
fn heads(ops: &mut [Op]) -> Vec<bool> {
    let mut heads = vec![false; ops.len() + 1];
    for op in ops {
        if let Some(t) = target(op) {
            heads[*t as usize] = true;
        }
    }
    heads
}

// How many values live through all of a loop.
fn held(ops: &mut [Op], facts: &Facts, inside: &[u32], stamp: u32) -> usize {
    let mut all = Vec::new();
    for op in ops {
        inputs(op, |s| {
            if let R(r) = *s
                && (inside[r as usize] != stamp || facts.defs[r as usize] != 1)
                && !all.contains(&r)
            {
                all.push(r);
            }
        });
        if all.len() > ROOM {
            break;
        }
    }
    all.len()
}

// The loads and guards that can move, with what they need, in order.
fn find(
    ops: &mut [Op],
    inside: &mut [u32],
    mine: impl Fn(usize) -> bool,
    heads: &[bool],
    facts: &Facts,
    (top, end, writes, stamp): (usize, usize, u8, u32),
) -> Vec<usize> {
    let (mut certain, mut clean) = (true, true);
    let mut can: Vec<(usize, bool)> = Vec::new();
    // Objects that the first turn always reads.
    let mut read = Vec::new();
    // A load costs little, and less than a register that is missing later.
    let mut most = ROOM.saturating_sub(held(&mut ops[top..=end], facts, inside, stamp));
    for i in top..=end {
        certain &= i == top || !heads[i];
        let mut fixed = true;
        inputs(&mut ops[i], |s| {
            fixed &= !matches!(s, R(r) if inside[*r as usize] == stamp);
        });
        let single = match outputs(&mut ops[i]) {
            [d] => facts.defs[*d as usize] == 1,
            d => d.is_empty(),
        };
        // Whether the first turn always gets here.
        let sure = certain && clean;
        // Whether it can move, and whether that is worth a register.
        let (can_move, wanted) = match ops[i] {
            _ if !fixed || !single || !mine(i) => (false, false),
            Op::Set { .. } | Op::Un { .. } | Op::Cast { .. } | Op::Addr { .. } => (true, false),
            Op::Bin { op, ty, .. } => {
                let stops = !ty.float() && matches!(op, Bin::Div | Bin::Rem);
                (!stops, false)
            }
            Op::Load { ty, base, i, .. } => {
                let part = match base {
                    R(r) if facts.bases[r as usize] == Base::Storage => STORAGE,
                    _ if ty == U64 => OBJECTS,
                    _ => ELEMENTS,
                };
                let object = part != ELEMENTS
                    && matches!(i, K(0..5))
                    && matches!(base, R(r) if facts.objects[r as usize] || read.contains(&r));
                let yes = writes & part == 0 && (sure || object) && most > 0;
                most -= usize::from(yes);
                (yes, yes)
            }
            Op::Guard { .. } => (sure, sure),
            _ => (false, false),
        };
        if can_move {
            if let [d] = outputs(&mut ops[i]) {
                inside[*d as usize] = 0;
            }
            can.push((i, wanted));
        }
        match ops[i] {
            Op::Load {
                base: R(r),
                i: K(0..5),
                ty: U64,
                ..
            } if sure => read.push(r),
            Op::Branch { .. } | Op::Jump { .. } | Op::Ret { .. } => certain = false,
            Op::Trap { .. } | Op::Exit { .. } => certain = false,
            Op::Guard { .. } | Op::Store { .. } | Op::Call { .. } | Op::Host { .. } => {
                clean &= can_move;
            }
            _ => {}
        }
    }
    let mut needed: Vec<Reg> = Vec::new();
    let mut found = Vec::new();
    for (i, wanted) in can.into_iter().rev() {
        if wanted || outputs(&mut ops[i]).iter().any(|d| needed.contains(d)) {
            inputs(&mut ops[i], |s| {
                if let R(r) = *s {
                    needed.push(r);
                }
            });
            found.push(i);
        }
    }
    found.reverse();
    found
}

fn insert(ops: &mut Vec<Op>, mut before: Vec<(usize, usize, Vec<Op>)>, keep: &[bool]) {
    if before.is_empty() {
        return;
    }
    before.sort_by_key(|b| b.0);
    // Where an operation is now, and where the code before its loop starts.
    let (mut at, mut early) = (Vec::new(), Vec::new());
    let mut out = Vec::with_capacity(ops.len() + 16);
    let mut next = before.iter_mut().peekable();
    let mut froms = Vec::new();
    for (i, op) in std::mem::take(ops).into_iter().enumerate() {
        early.push(out.len() as u32);
        if let Some((_, _, body)) = next.next_if(|b| b.0 == i) {
            out.append(body);
            froms.resize(out.len(), usize::MAX);
        }
        at.push(out.len() as u32);
        if keep[i] {
            out.push(op);
            froms.push(i);
        }
    }
    for (op, from) in out.iter_mut().zip(froms) {
        if let Some(t) = target(op) {
            let k = *t as usize;
            let region = before.iter().find(|b| b.0 == k);
            *t = match region {
                Some((top, end, _)) if !(*top..=*end).contains(&from) => early[k],
                _ => at[k],
            };
        }
    }
    *ops = out;
}

// `top: if done go on; ...; jump top` tests at the end instead, so its body
// runs in every turn. The first test stays where it is.
fn turn(ops: &mut [Op]) -> bool {
    let mut any = false;
    for i in 1..ops.len() {
        let Op::Jump { to } = ops[i] else { continue };
        let top = to as usize;
        if top + 1 >= i {
            continue;
        }
        if let Op::Branch {
            op,
            ty,
            a,
            b,
            when,
            to,
        } = ops[top]
            && to as usize == i + 1
        {
            ops[i] = Op::Branch {
                op,
                ty,
                a,
                b,
                when: !when,
                to: top as u32 + 1,
            };
            for op in &mut ops[top + 1..i] {
                if let Some(t) = target(op).filter(|t| **t == top as u32) {
                    *t = i as u32;
                }
            }
            any = true;
        }
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;
    // while i < len(xs): guard i < len(ys); load both; i += 1
    fn program(store: Option<Op>) -> Module {
        let load = |d, base, i| Op::Load {
            ty: U64,
            d,
            base,
            i,
        };
        let mut ops = vec![
            load(3, R(0), K(1)),
            Op::Branch {
                op: Bin::Lt,
                ty: U64,
                a: R(2),
                b: R(3),
                when: false,
                to: 0,
            },
            load(4, R(1), K(1)),
            Op::Guard {
                op: Bin::Lt,
                ty: U64,
                a: R(2),
                b: R(4),
                trap: 0,
            },
            load(5, R(1), K(0)),
            load(6, R(5), R(2)),
        ];
        ops.extend(store);
        ops.push(Op::Bin {
            op: Bin::Add,
            ty: U64,
            d: 2,
            a: R(2),
            b: K(1),
        });
        ops.push(Op::Jump { to: 0 });
        let n = ops.len() as u32;
        if let Op::Branch { to, .. } = &mut ops[1] {
            *to = n;
        }
        ops.push(Op::Exit { v: R(6) });
        Module {
            regs: vec![U64; 7],
            funcs: vec![Func {
                params: vec![0, 1, 2],
                ops,
                ..Func::default()
            }],
            ..Module::default()
        }
    }
    fn left(m: &Module) -> usize {
        let ops = &m.funcs[0].ops;
        let last = ops
            .iter()
            .rposition(|o| matches!(o, Op::Branch { .. } | Op::Jump { .. }))
            .unwrap();
        let (Op::Branch { to, .. } | Op::Jump { to }) = ops[last] else {
            unreachable!()
        };
        ops[to as usize..last]
            .iter()
            .filter(|o| matches!(o, Op::Load { .. }))
            .count()
    }
    #[test]
    fn addresses_and_lengths_leave_the_loop() {
        // The test at the end lets the body run in every turn.
        let mut m = program(None);
        assert!(hoist(&mut m));
        assert_eq!(left(&m), 3);
        assert!(matches!(m.funcs[0].ops[0], Op::Load { base: R(0), .. }));
        assert!(hoist(&mut m));
        assert_eq!(left(&m), 1);
        let store = |ty| Op::Store {
            ty,
            base: R(5),
            i: R(2),
            v: K(1),
        };
        let mut m = program(Some(store(Ty::I(64))));
        while hoist(&mut m) {}
        assert_eq!(left(&m), 1);
        let mut m = program(Some(store(U64)));
        assert!(!hoist(&mut m));
        assert_eq!(left(&m), 4);
    }
}
