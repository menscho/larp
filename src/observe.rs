//! What a pure function does on boundary, literal and random inputs, and
//! whether an edit changed it. Agreement on samples is never a proof.
use crate::{
    ir::{self, Func, Module, Op, Src, eval},
    json::{Map, Value, json},
    program::{self, Goal, Program},
    syntax::{Node, Result},
    types::{Ty, effects},
};
use std::collections::BTreeMap;

const CASES: usize = 512;
/// Steps for one call, for one function and for an edit with its callers.
const CALL: u64 = 50_000;
const EACH: u64 = 1_000_000;
const TOTAL: u64 = 4_000_000;

/// A program with every pure function of scalar parameters ready to call.
pub struct Subject {
    p: Program,
    m: Module,
}
impl Subject {
    pub fn new(forms: &[Node]) -> Option<Self> {
        // An edit's own limits were checked before. Helpers nobody calls may
        // need more here, which then only costs the comparison.
        let mut p = program::compile(forms, Goal::Probe, None, None).ok()?;
        let m = p.module.take()?.ok()?;
        Some(Self { p, m })
    }
    fn find(&self, name: &str) -> Option<usize> {
        self.p.facts.iter().position(|f| !f.test && f.name == name)
    }
    fn func(&self, i: usize) -> &Func {
        &self.m.funcs[i]
    }
    fn types(&self, i: usize) -> Vec<Ty> {
        let f = self.func(i).params.iter();
        f.map(|r| self.m.regs[*r as usize]).collect()
    }
    /// Why a function cannot be called with chosen values.
    fn obstacle(&self, i: usize) -> Option<String> {
        let f = &self.p.facts[i];
        if f.effects != 0 {
            return Some(format!("uses {}", effects(f.effects).join(" ")));
        }
        (!self.p.roots.contains(&i)).then(|| "needs scalar parameters".into())
    }
    fn calls(&self, i: usize) -> impl Iterator<Item = usize> {
        self.func(i).ops.iter().filter_map(|op| match op {
            Op::Call { f, .. } => Some(*f as usize),
            _ => None,
        })
    }
    /// Constants that the function or its callees compare or compute with.
    fn literals(&self, i: usize, out: &mut Vec<(Ty, u64)>, seen: &mut Vec<usize>) {
        if seen.contains(&i) {
            return;
        }
        seen.push(i);
        for op in &self.func(i).ops {
            let (ty, pair) = match op {
                Op::Bin { ty, a, b, .. }
                | Op::Branch { ty, a, b, .. }
                | Op::Guard { ty, a, b, .. } => (*ty, [*a, *b]),
                _ => continue,
            };
            for s in pair {
                if let Src::K(k) = s
                    && !out.contains(&(ty, k))
                    && out.len() < 48
                {
                    out.push((ty, k));
                }
            }
        }
        for f in self.calls(i) {
            self.literals(f, out, seen);
        }
    }
}

#[derive(PartialEq, Clone)]
enum Seen {
    Value(Vec<u64>),
    Trap(String),
    Fuel,
}

struct Probe<'a> {
    vm: eval::Machine<'a>,
    f: u32,
    returns: &'a [Ty],
}
impl<'a> Probe<'a> {
    fn new(s: &'a Subject, i: usize) -> Option<Self> {
        Some(Self {
            vm: eval::Machine::new(&s.m, &[], &[], &eval::Limits::default())?,
            f: i as u32,
            returns: &s.func(i).returns,
        })
    }
    fn call(&mut self, args: &[u64], left: &mut u64) -> Seen {
        self.path(args, left).0
    }
    /// The step count tells most different paths apart.
    fn path(&mut self, args: &[u64], left: &mut u64) -> (Seen, u64) {
        let fuel = CALL.min(*left);
        let (end, steps) = self.vm.call(self.f, args, fuel);
        // Empty functions still cost the call.
        *left = left.saturating_sub(steps + 20);
        let seen = match end {
            eval::End::Exit(_) => match self.vm.results() {
                Ok(v) => Seen::Value(
                    v.iter()
                        .zip(self.returns)
                        .map(|(v, ty)| tidy(*ty, *v))
                        .collect(),
                ),
                Err(text) => Seen::Trap(text),
            },
            _ => Seen::Fuel,
        };
        (seen, steps)
    }
    fn show(&self, s: &Seen) -> String {
        match s {
            Seen::Value(v) => {
                let parts: Vec<_> = self
                    .returns
                    .iter()
                    .zip(v)
                    .map(|(t, v)| show(*t, *v))
                    .collect();
                match parts.as_slice() {
                    [] => "void".into(),
                    [one] => one.clone(),
                    more => format!("({})", more.join(" ")),
                }
            }
            Seen::Trap(code) => code.clone(),
            Seen::Fuel => format!("no result after {CALL} steps"),
        }
    }
}

/// Every NaN counts as the same value.
fn tidy(ty: Ty, v: u64) -> u64 {
    match ty {
        Ty::F(32) if f32::from_bits(v as u32).is_nan() => f32::NAN.to_bits().into(),
        Ty::F(64) if f64::from_bits(v).is_nan() => f64::NAN.to_bits(),
        _ => v,
    }
}
fn show(ty: Ty, v: u64) -> String {
    match ty {
        Ty::Bool => (v != 0).to_string(),
        Ty::I(_) => (v as i64).to_string(),
        Ty::F(_) => ir::show_float(ty, v),
        _ => v.to_string(),
    }
}

struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
}

/// Simple values first, then limits, then neighbors of the literals in use.
fn pool(ty: Ty, literals: &[(Ty, u64)]) -> Vec<u64> {
    let mut out: Vec<u64> = match ty {
        Ty::Bool => return vec![0, 1],
        Ty::F(_) => [
            0.0, 1.0, -1.0, 2.0, 0.5, 10.0, 100.0, -0.0, 1.5, -2.5, 1e9, 1e-9,
        ]
        .into_iter()
        .chain([f64::MAX, f64::INFINITY, f64::NEG_INFINITY, f64::NAN])
        .map(|v: f64| tidy(ty, ir::cast(Ty::F(64), ty, v.to_bits())))
        .collect(),
        _ => {
            let top = u64::MAX >> (64 - u32::from(ty.bits()) + u32::from(matches!(ty, Ty::I(_))));
            let ends = [top, top - 1, top / 2, !top, !top + 1].map(|v| ir::extend(ty, v));
            [0, 1, 2, 3, u64::MAX, 5, 7, 8, 10, 100]
                .map(|v| ir::extend(ty, v))
                .into_iter()
                .chain(ends)
                .collect()
        }
    };
    for &(from, k) in literals {
        if ty.float() {
            let v = f64::from_bits(ir::cast(from, Ty::F(64), k));
            for v in [v, v.next_down(), v.next_up(), v - 1.0, v + 1.0] {
                out.push(tidy(ty, ir::cast(Ty::F(64), ty, v.to_bits())));
            }
        } else {
            let k = if from.float() {
                ir::cast(from, Ty::I(64), k)
            } else {
                k
            };
            out.extend([k, k.wrapping_sub(1), k.wrapping_add(1)].map(|k| ir::extend(ty, k)));
        }
    }
    let mut seen = crate::memory::HashSet::default();
    out.retain(|v| seen.insert(*v));
    out
}

/// Distinct inputs: all combinations of a small pool, or else each parameter
/// alone, pairs of equal values and random mixtures.
fn cases(types: &[Ty], literals: &[(Ty, u64)]) -> Vec<Vec<u64>> {
    let pools: Vec<_> = types.iter().map(|t| pool(*t, literals)).collect();
    let all = pools.iter().try_fold(1usize, |n, p| n.checked_mul(p.len()));
    let mut out = Vec::new();
    if let Some(n) = all.filter(|n| *n <= CASES) {
        for mut i in 0..n {
            let mut row = Vec::new();
            for p in &pools {
                row.push(p[i % p.len()]);
                i /= p.len();
            }
            out.push(row);
        }
    } else {
        for base in [0, 1] {
            for (k, p) in pools.iter().enumerate() {
                for v in p {
                    let mut row: Vec<_> = pools.iter().map(|p| p[base]).collect();
                    row[k] = *v;
                    out.push(row);
                }
            }
        }
        out.truncate(CASES / 2);
    }
    let mut r = Random(0x9e37_79b9_7f4a_7c15);
    // Small domains run out of new inputs, so the attempts are bounded.
    for _ in 0..CASES {
        let mut row: Vec<u64> = Vec::new();
        for (i, (ty, p)) in types.iter().zip(&pools).enumerate() {
            let x = r.next();
            let v = (x >> 8) >> (r.next() % 56);
            row.push(match x % 8 {
                0..=3 => p[v as usize % p.len()],
                4 if i > 0 && types[i - 1] == *ty => row[i - 1],
                4 | 5 => ir::cast(Ty::I(64), *ty, v % 64),
                _ if ty.float() => ir::cast(Ty::F(64), *ty, (v as i64 as f64 / 256.0).to_bits()),
                _ if *ty == Ty::Bool => v & 1,
                6 => ir::extend(*ty, v),
                _ => ir::extend(*ty, !v),
            });
        }
        out.push(row);
    }
    let mut seen = crate::memory::HashSet::default();
    out.retain(|row| seen.insert(row.clone()));
    out.truncate(CASES);
    out
}

/// Simpler values of the same type, the boldest step first.
fn simpler(ty: Ty, v: u64) -> Vec<u64> {
    let mut out = Vec::new();
    match ty {
        Ty::F(_) => {
            let x = f64::from_bits(ir::cast(ty, Ty::F(64), v));
            // Large values are whole already, and the cast would limit them.
            let whole = |x: f64| if x.abs() < 1e15 { x as i64 as f64 } else { x };
            for y in [0.0, 1.0, -1.0, whole(x), whole(x / 2.0)] {
                if y.to_bits() != x.to_bits() && (x.is_nan() || y.abs() <= x.abs()) {
                    out.push(ir::cast(Ty::F(64), ty, y.to_bits()));
                }
            }
        }
        Ty::I(_) => {
            let mut d = v as i64;
            while d != 0 {
                out.push((v as i64 - d) as u64);
                d /= 2;
            }
        }
        _ => {
            let mut d = v;
            while d != 0 {
                out.push(v - d);
                d /= 2;
            }
        }
    }
    out.retain(|y| *y != v);
    out
}

/// Compare one function in two programs.
fn compare(old: &Subject, a: usize, new: &Subject, b: usize, left: &mut u64) -> Value {
    for (s, i) in [(old, a), (new, b)] {
        if let Some(why) = s.obstacle(i) {
            return json!({"skipped":why});
        }
    }
    let types = new.types(b);
    if old.types(a) != types || old.func(a).returns != new.func(b).returns {
        return json!({"skipped":"signature changed"});
    }
    let mut literals = Vec::new();
    new.literals(b, &mut literals, &mut Vec::new());
    old.literals(a, &mut literals, &mut Vec::new());
    let (Some(mut x), Some(mut y)) = (Probe::new(old, a), Probe::new(new, b)) else {
        return json!({"skipped":"needs too much storage"});
    };
    let (mut tried, mut differ) = (0, 0);
    let mut first = None;
    let share = EACH.min(*left);
    let mut mine = share;
    for row in cases(&types, &literals) {
        let (p, steps) = x.path(&row, &mut mine);
        let q = y.call(&row, &mut mine);
        if mine == 0 && (p == Seen::Fuel || q == Seen::Fuel) {
            break;
        }
        // A slow old version proves nothing. A new one that runs fifty times
        // longer than a finished old one probably never ends.
        if p == Seen::Fuel || q == Seen::Fuel && steps > CALL / 50 {
            continue;
        }
        if p == Seen::Trap("unsupported".into()) || q == Seen::Trap("unsupported".into()) {
            return json!({"skipped":"uses an operation the evaluator lacks"});
        }
        tried += 1;
        if p != q {
            differ += 1;
            first.get_or_insert((row, p, q));
        }
    }
    *left -= share - mine;
    let Some((mut row, mut p, mut q)) = first else {
        return if tried == 0 {
            json!({"skipped":"too slow to sample"})
        } else {
            json!({"same":tried})
        };
    };
    // Shrink while the two versions still disagree.
    let mut budget = 2 * CALL;
    'shrink: loop {
        for k in 0..row.len() {
            for v in simpler(types[k], row[k]) {
                let mut next = row.clone();
                next[k] = v;
                let (s, t) = (x.call(&next, &mut budget), y.call(&next, &mut budget));
                if budget == 0 {
                    break 'shrink;
                }
                if s != t && s != Seen::Fuel && (t != Seen::Fuel || q == Seen::Fuel) {
                    (row, p, q) = (next, s, t);
                    continue 'shrink;
                }
            }
        }
        break;
    }
    let args: Vec<_> = types.iter().zip(&row).map(|(t, v)| show(*t, *v)).collect();
    json!({"args":args,"old":x.show(&p),"new":y.show(&q),"differ":differ,"inputs":tried})
}

/// The function that an instance such as `most:u64` comes from.
fn source(name: &str) -> &str {
    name.split(':').next().unwrap_or(name)
}

/// Compare the named functions, and report callers whose behavior moved with
/// them. Without names, compare every function that both programs define.
pub fn diff(old: &[Node], new: &[Node], names: Option<&[String]>) -> Result<Value> {
    let skipped = || json!({"skipped":"outside the evaluator"});
    let (Some(old), Some(new)) = (Subject::new(old), Subject::new(new)) else {
        return Ok(skipped());
    };
    // A comparison of whole files may take its time.
    let mut left = if names.is_some() { TOTAL } else { 100 * TOTAL };
    let mut out = Map::new();
    let mut touched = vec![false; new.p.facts.len()];
    let mut queue = Vec::new();
    for (i, f) in new.p.facts.iter().enumerate() {
        if f.test
            || f.name == "main"
            || names.is_some_and(|n| !n.iter().any(|n| n == source(&f.name)))
        {
            continue;
        }
        if let Some(a) = old.find(&f.name) {
            out.insert(f.name.clone(), compare(&old, a, &new, i, &mut left));
        } else if names.is_none() {
            out.insert(f.name.clone(), json!({"skipped":"added"}));
        }
        touched[i] = true;
        queue.push(i);
    }
    if names.is_none() {
        for f in old.p.facts.iter().filter(|f| !f.test && f.name != "main") {
            if new.find(&f.name).is_none() {
                out.insert(f.name.clone(), json!({"skipped":"removed"}));
            }
        }
        return Ok(Value::Object(out));
    }
    let mut callers: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..new.p.facts.len() {
        for f in new.calls(i) {
            callers.entry(f).or_default().push(i);
        }
    }
    while let Some(i) = queue.pop() {
        for &c in callers.get(&i).into_iter().flatten() {
            if std::mem::replace(&mut touched[c], true) {
                continue;
            }
            queue.push(c);
            let f = &new.p.facts[c];
            if let Some(a) = old.find(&f.name) {
                let r = compare(&old, a, &new, c, &mut left);
                if r.get("old").is_some() {
                    out.insert(f.name.clone(), r);
                }
            }
        }
    }
    Ok(Value::Object(out))
}

/// Tests that record what each pure function returns today. They notice a
/// later change. Whether today's results are right is for the author to check.
pub fn gentests(forms: &[Node]) -> String {
    let mut out = String::from("; Observed results. Review them before relying on them.\n");
    let Some(s) = Subject::new(forms) else {
        return out;
    };
    for i in 0..s.p.facts.len() {
        if !s.p.roots.contains(&i) || s.p.facts[i].name.contains(':') {
            continue;
        }
        let name = &s.p.facts[i].name;
        let types = s.types(i);
        let mut literals = Vec::new();
        s.literals(i, &mut literals, &mut Vec::new());
        let Some(mut probe) = Probe::new(&s, i) else {
            continue;
        };
        let [ty] = *probe.returns else {
            continue;
        };
        let mut left = EACH;
        let mut rows = Vec::new();
        let near = |ty: Ty, v: u64| {
            literals.iter().any(|(t, k)| {
                *t == ty
                    && !ty.float()
                    && k.wrapping_add(1) > 2
                    && ir::extend(ty, v.wrapping_sub(*k).wrapping_add(1)) < 3
            })
        };
        for row in cases(&types, &literals) {
            let (r, steps) = probe.path(&row, &mut left);
            if r == Seen::Fuel {
                continue;
            }
            let args: Vec<_> = types.iter().zip(&row).map(|(t, v)| show(*t, *v)).collect();
            let same = |i: usize| args[i] == "0" || args[..i].contains(&args[i]);
            let dull = (1..args.len()).any(same);
            let args: String = args.iter().map(|a| format!(" {a}")).collect();
            let far = !types.iter().zip(&row).any(|(t, v)| near(*t, *v));
            rows.push(((dull, far, args.len()), args, r, steps));
        }
        // Inputs next to a literal notice shifted limits, and short ones read
        // best. Take one for each path, then new results, then the first.
        crate::memory::sort_by(&mut rows, |a, b| a.0.cmp(&b.0));
        let mut picked: Vec<usize> = Vec::new();
        for (most, rule) in [(4, 0), (6, 1), (8, 2)] {
            for (k, row) in rows.iter().enumerate() {
                let old = |j: &usize| match rule {
                    0 => rows[*j].3 == row.3,
                    1 => rows[*j].2 == row.2,
                    _ => *j == k,
                };
                if picked.len() < most && !picked.iter().any(old) {
                    picked.push(k);
                }
            }
        }
        let (mut asserts, mut notes) = (String::new(), String::new());
        for k in picked {
            let (_, args, r, _) = &rows[k];
            let text = probe.show(r);
            match r {
                Seen::Trap(code) if code == "unsupported" => break,
                Seen::Trap(_) => notes.push_str(&format!("; ({name}{args}) stops with {text}\n")),
                _ if text == "nan" => continue,
                _ if ty == Ty::Bool && text == "true" => {
                    asserts.push_str(&format!(" (assert ({name}{args}))"));
                }
                _ if ty == Ty::Bool => asserts.push_str(&format!(" (assert (not ({name}{args})))")),
                _ => asserts.push_str(&format!(" (assert (== ({name}{args}) {text}))")),
            }
        }
        out.push_str(&notes);
        if !asserts.is_empty() {
            let mut id = format!("{name}_seen");
            while s.p.facts.iter().any(|f| f.name == id) {
                id.push('_');
            }
            out.push_str(&format!("(test {id}{asserts} true)\n"));
        }
        if out.len() > 262144 {
            break;
        }
    }
    out
}
