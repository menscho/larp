//! The iterators of itertools. Only their sources are kept in memory, each
//! value is made when a loop asks for it.
use super::loops::Iter;
use super::*;

pub enum Tool<'a> {
    /// Values of pools at positions, which a function of the library moves on.
    Pick {
        pools: Vec<Value>,
        ix: Value,
        /// 0 before the first state, 1 after it, 2 when there is none.
        on: Reg,
        next: &'static str,
        arg: Value,
        shape: Shape,
        n: &'a Node<'a>,
    },
    Chain(Vec<Iter<'a>>, Reg, &'a Node<'a>),
    Slice {
        it: Iter<'a>,
        i: Reg,
        want: Reg,
        end: Src,
        by: Src,
    },
    Cycle(Value, Reg),
    Repeat(Value, Option<Reg>),
    While(&'a Node<'a>, Iter<'a>),
    /// Drops values until the register is set.
    Until(&'a Node<'a>, Iter<'a>, Reg),
    Sums {
        f: Option<&'a Node<'a>>,
        it: Iter<'a>,
        now: Value,
        on: Reg,
        first: Option<Value>,
        n: &'a Node<'a>,
    },
    Longest {
        lists: Vec<(Value, &'a Node<'a>)>,
        i: Reg,
        most: Src,
        fill: Value,
        n: &'a Node<'a>,
    },
    Star(&'a Node<'a>, Iter<'a>),
}

#[derive(Clone, Copy)]
pub enum Shape {
    /// A tuple of this many values.
    Tuple(usize),
    /// A tuple whose length is known at run time.
    Row(Src),
    /// One value of each list in a list.
    Each,
}

pub const NAMES: &str = "accumulate chain combinations combinations_with_replacement count cycle
    dropwhile filterfalse groupby islice pairwise permutations product repeat starmap takewhile
    zip_longest";

/// Up to this length a tuple is kept in registers.
const SHORT: usize = 8;

impl<'a> Plain<'a> {
    pub fn tool(&mut self, name: &str, args: &'a [Node<'a>], n: &'a Node<'a>) -> Result<Iter<'a>> {
        let at = n.span;
        let (mut all, mut named) = (Vec::new(), Vec::new());
        for a in args {
            match a.call() {
                Ok(("named", [name, v])) => named.push((name.atom().unwrap_or(""), v)),
                _ => all.push(a),
            }
        }
        let star = all.iter().any(|a| matches!(a.call(), Ok(("*", [_]))));
        let wrong = || {
            let text = format!("itertools.{name} is not supported with these arguments");
            Err(at.err("E_PLAIN", text))
        };
        let key = match (name, &named[..]) {
            (_, []) => None,
            ("product", [("repeat", v)])
            | ("accumulate", [("initial", v)])
            | ("groupby", [("key", v)])
            | ("zip_longest", [("fillvalue", v)])
            | ("repeat", [("times", v)])
            | ("count", [("step" | "start", v)])
            | ("permutations" | "combinations" | "combinations_with_replacement", [("r", v)]) => {
                Some(*v)
            }
            _ => return wrong(),
        };
        if star && !matches!((name, &all[..]), ("product" | "chain", [_])) {
            return wrong();
        }
        let tool = match (name, &all[..]) {
            ("permutations" | "combinations" | "combinations_with_replacement", [x, rest @ ..])
                if rest.len() < 2
                    && (name == "permutations" || rest.len() == 1 || key.is_some()) =>
            {
                let pool = self.collect(x)?;
                let pool = self.keep(&pool);
                let size = self.length(&pool);
                let r = match rest.first().copied().or(key).filter(|r| !r.is("None")) {
                    Some(r) => r,
                    None => return self.choose(pool, size, size, None, name, n),
                };
                let short = self
                    .constant(r)
                    .and_then(|k| usize::try_from(k).ok())
                    .filter(|k| (1..=SHORT).contains(k));
                let r = self.whole(r)?;
                let r = self.keep(&r).p[0];
                self.check(Bin::Ge, I64, r, Src::K(0), "R_VALUE", at);
                return self.choose(pool, size, r, short, name, n);
            }
            ("product", [x]) if star => {
                let pools = self.collect(&x.call()?.1[0])?;
                let pools = self.keep(&pools);
                let good = matches!(pools.t, T::List(c)
                    if matches!(self.of(c), T::List(_) | T::Row(_) | T::Str | T::Any));
                if !good || key.is_some() {
                    return wrong();
                }
                let sizes = self.lib("_lengths", std::slice::from_ref(&pools), at)?;
                return self.odometer(vec![pools], &sizes, Shape::Each, n);
            }
            ("product", _) => {
                let mut pools = Vec::new();
                for x in &all {
                    let pool = self.collect(x)?;
                    pools.push(self.keep(&pool));
                }
                let times = match key {
                    None => Some(1),
                    Some(v) => self.constant(v).and_then(|k| usize::try_from(k).ok()),
                };
                let shape = match times {
                    Some(k) if k > 0 && (k == 1 || k * pools.len() <= SHORT) => {
                        let len = k * pools.len();
                        pools = pools.into_iter().cycle().take(len).collect();
                        Shape::Tuple(pools.len())
                    }
                    _ if pools.len() == 1 => {
                        let r = self.whole(key.unwrap_or(n))?;
                        let r = self.keep(&r).p[0];
                        self.check(Bin::Ge, I64, r, Src::K(0), "R_VALUE", at);
                        Shape::Row(r)
                    }
                    _ => return wrong(),
                };
                let c = self.int_cell;
                let sizes = self.empty(T::List(c), 0);
                match shape {
                    Shape::Row(r) => {
                        let len = self.length(&pools[0]);
                        let i = self.start(Src::K(0));
                        let (head, stop) = (self.b.label(), self.b.label());
                        self.b.mark(head);
                        self.b.branch(Bin::Lt, I64, Src::R(i), r, false, stop);
                        self.append(&sizes, &Value::new(T::Int, &[len]), at)?;
                        let next = self.b.bin(Bin::Add, U64, Src::R(i), Src::K(1));
                        self.b.set(i, next);
                        self.b.jump(head);
                        self.b.mark(stop);
                    }
                    _ => {
                        for pool in &pools {
                            let len = self.length(pool);
                            self.append(&sizes, &Value::new(T::Int, &[len]), at)?;
                        }
                    }
                }
                return self.odometer(pools, &sizes, shape, n);
            }
            ("chain", [x]) if star => {
                let xs = self.collect(&x.call()?.1[0])?;
                let v = self.lib("_flat", &[xs], at)?;
                return self.over(&v, at);
            }
            ("chain", _) => {
                let mut its = Vec::new();
                for x in &all {
                    its.push(self.open(x)?);
                }
                Tool::Chain(its, self.start(Src::K(0)), n)
            }
            ("chain.from_iterable", [x]) => {
                let xs = self.collect(x)?;
                let v = self.lib("_flat", &[xs], at)?;
                return self.over(&v, at);
            }
            ("count", _) if all.len() < 3 => {
                let of = |s: &str| named.iter().find(|a| a.0 == s).map(|a| a.1);
                let mut parts = [Src::K(0), Src::K(1)];
                for (i, name) in ["start", "step"].into_iter().enumerate() {
                    if let Some(v) = all.get(i).copied().or(of(name)) {
                        let v = self.whole(v)?;
                        parts[i] = self.keep(&v).p[0];
                    }
                }
                let [from, by] = parts;
                let end = Src::K(i64::MAX as u64);
                let left = (by != Src::K(1)).then(|| self.start(end));
                let i = self.start(from);
                return Ok(Iter::Range { i, end, by, left });
            }
            ("islice", [x, ends @ ..]) if (1..4).contains(&ends.len()) => {
                let it = self.open(x)?;
                let (from, end, by) = match ends {
                    [end] => (None, Some(*end), None),
                    [from, end, by @ ..] => (Some(*from), Some(*end), by.first().copied()),
                    [] => (None, None, None),
                };
                let mut ends = [Src::K(0), Src::K(i64::MAX as u64), Src::K(1)];
                for (i, x) in [from, end, by].into_iter().enumerate() {
                    if let Some(x) = x.filter(|x| !x.is("None")) {
                        let v = self.whole(x)?;
                        ends[i] = self.keep(&v).p[0];
                        let least = Src::K((i == 2).into());
                        self.check(Bin::Ge, I64, ends[i], least, "R_VALUE", at);
                    }
                }
                let [from, end, by] = ends;
                let (i, want) = (self.start(Src::K(0)), self.start(from));
                Tool::Slice {
                    it,
                    i,
                    want,
                    end,
                    by,
                }
            }
            ("cycle", [x]) => {
                let v = self.collect(x)?;
                let v = self.keep(&v);
                Tool::Cycle(v, self.start(Src::K(0)))
            }
            ("repeat", [x, rest @ ..]) if rest.len() < 2 => {
                let v = self.expr(x)?;
                let v = self.keep(&v);
                let left = match rest.first().copied().or(key) {
                    Some(k) => {
                        let k = self.whole(k)?;
                        let k = self.b.bin(Bin::Max, I64, k.p[0], Src::K(0));
                        Some(self.start(k))
                    }
                    None => None,
                };
                Tool::Repeat(v, left)
            }
            ("takewhile", [f, x]) => Tool::While(f, self.open(x)?),
            ("dropwhile", [f, x]) => {
                let it = self.open(x)?;
                Tool::Until(f, it, self.start(Src::K(0)))
            }
            ("filterfalse", [f, x]) => {
                let (it, keep) = (Box::new(self.open(x)?), false);
                return Ok(Iter::Filter { f, it, keep });
            }
            ("starmap", [f, x]) => Tool::Star(f, self.open(x)?),
            ("pairwise", [x]) => {
                let v = self.collect(x)?;
                let v = self.keep(&v);
                let both = [0, 1].map(|k| Iter::List {
                    v: v.clone(),
                    i: self.start(Src::K(k)),
                });
                return Ok(Iter::Zip(both.into(), n));
            }
            ("accumulate", [x, rest @ ..]) if rest.len() < 2 => {
                let it = self.open(x)?;
                let first = match key.filter(|k| !k.is("None")) {
                    Some(v) => {
                        let v = self.expr(v)?;
                        Some(self.keep(&v))
                    }
                    None => None,
                };
                let c = self.cell_at(n, "sum");
                let t = self.of(c);
                let p = self.fresh(t).into_iter().map(Src::R).collect();
                Tool::Sums {
                    f: rest.first().copied().filter(|f| !f.is("None")),
                    it,
                    now: Value { t, p },
                    on: self.start(Src::K(0)),
                    first,
                    n,
                }
            }
            ("groupby", [x, rest @ ..]) if rest.len() < 2 => {
                let xs = self.collect(x)?;
                let key = rest.first().copied().or(key).filter(|k| !k.is("None"));
                let keys = match key {
                    None => xs.clone(),
                    Some(f) => {
                        let c = self.cell_at(n, "keys");
                        let keys = self.empty(T::List(c), 0);
                        let it = self.over(&xs, at)?;
                        self.drain(it, at, &mut |p, v| {
                            let k = p.apply(f, std::slice::from_ref(v))?;
                            p.append(&keys, &k, at)
                        })?;
                        keys
                    }
                };
                let v = self.lib("_groups", &[xs, keys], at)?;
                return self.over(&v, at);
            }
            ("zip_longest", _) => {
                let fill = match key {
                    Some(v) => self.expr(v)?,
                    None => Value::none(),
                };
                let fill = self.keep(&fill);
                let (mut lists, mut most) = (Vec::new(), Src::K(0));
                for x in &all {
                    let v = self.collect(x)?;
                    let v = self.keep(&v);
                    let len = self.length(&v);
                    most = self.b.bin(Bin::Max, I64, most, len);
                    lists.push((v, *x));
                }
                Tool::Longest {
                    lists,
                    i: self.start(Src::K(0)),
                    most,
                    fill,
                    n,
                }
            }
            _ => return wrong(),
        };
        Ok(Iter::Tool(Box::new(tool)))
    }
    fn choose(
        &mut self,
        pool: Value,
        size: Src,
        r: Src,
        short: Option<usize>,
        name: &str,
        n: &'a Node<'a>,
    ) -> Result<Iter<'a>> {
        let (next, len) = match name {
            "permutations" => ("_next_permutations", size),
            "combinations" => ("_next_combinations", r),
            _ => ("_next_combinations_with_replacement", r),
        };
        let on = self.start(Src::K(2));
        let none = self.b.label();
        if name == "combinations_with_replacement" {
            // An empty pool has the empty tuple and nothing else.
            let some = self.b.label();
            self.b.branch(Bin::Ne, U64, size, Src::K(0), true, some);
            self.b.branch(Bin::Ne, U64, r, Src::K(0), true, none);
            self.b.mark(some);
        } else {
            self.b.branch(Bin::Gt, I64, r, size, true, none);
        }
        self.b.set(on, Src::K(0));
        self.b.mark(none);
        // Without a first state the positions are never used.
        let count = self.b.reg(I64);
        self.b.set(count, Src::K(0));
        let skip = self.b.label();
        self.b
            .branch(Bin::Eq, I64, Src::R(on), Src::K(2), true, skip);
        self.b.set(count, len);
        self.b.mark(skip);
        let make = match name {
            "combinations_with_replacement" => "_zeros_of",
            _ => "_upto",
        };
        let ix = self.lib(make, &[Value::new(T::Int, &[Src::R(count)])], n.span)?;
        let ix = self.keep(&ix);
        let arg = if name == "permutations" { r } else { size };
        Ok(Iter::Tool(Box::new(Tool::Pick {
            pools: vec![pool],
            ix,
            on,
            next,
            arg: Value::new(T::Int, &[arg]),
            shape: short.map_or(Shape::Row(r), Shape::Tuple),
            n,
        })))
    }
    fn odometer(
        &mut self,
        pools: Vec<Value>,
        sizes: &Value,
        shape: Shape,
        n: &'a Node<'a>,
    ) -> Result<Iter<'a>> {
        let sizes = self.keep(sizes);
        let len = self.length(&sizes);
        let ix = self.lib("_zeros_of", &[Value::new(T::Int, &[len])], n.span)?;
        let ix = self.keep(&ix);
        let none = self.lib("_has_zero", std::slice::from_ref(&sizes), n.span)?;
        let state = self.b.bin(Bin::Mul, U64, none.p[0], Src::K(2));
        Ok(Iter::Tool(Box::new(Tool::Pick {
            pools,
            ix,
            on: self.start(state),
            next: "_next_product",
            arg: sizes,
            shape,
            n,
        })))
    }
    /// The answer of a function about a value.
    fn holds(&mut self, f: &'a Node<'a>, v: &Value, when: bool, to: u32) -> Result<()> {
        let good = self.apply(f, std::slice::from_ref(v))?;
        let t = self.truth(&good);
        self.b.branch(t.0, t.1, t.2, t.3, when, to);
        Ok(())
    }
    pub fn step_tool(&mut self, tool: &mut Tool<'a>, stop: u32, at: Span) -> Result<Value> {
        let (zero, one) = (Src::K(0), Src::K(1));
        match tool {
            Tool::Pick {
                pools,
                ix,
                on,
                next,
                arg,
                shape,
                n,
            } => {
                let ready = self.b.label();
                self.b.branch(Bin::Eq, I64, Src::R(*on), zero, true, ready);
                self.b.branch(Bin::Ne, I64, Src::R(*on), one, true, stop);
                let more = self.lib(next, &[ix.clone(), arg.clone()], at)?;
                self.b
                    .branch(Bin::Eq, Ty::Bool, more.p[0], zero, true, stop);
                self.b.mark(ready);
                self.b.set(*on, one);
                let row = |v: Value| match v.t {
                    T::List(c) => Value {
                        t: T::Row(c),
                        p: v.p,
                    },
                    _ => v,
                };
                match *shape {
                    Shape::Tuple(len) => {
                        let mut items = Vec::new();
                        for i in 0..len {
                            let k = self.element(ix, Src::K(i as u64)).p[0];
                            let pool = pools[i.min(pools.len() - 1)].clone();
                            items.push(self.element(&pool, k));
                        }
                        Ok(self.pack(n, &items))
                    }
                    Shape::Row(r) => {
                        let args = [pools[0].clone(), ix.clone(), Value::new(T::Int, &[r])];
                        Ok(row(self.lib("_picked", &args, at)?))
                    }
                    Shape::Each => {
                        let args = [pools[0].clone(), ix.clone()];
                        Ok(row(self.lib("_picked_each", &args, at)?))
                    }
                }
            }
            Tool::Chain(its, which, n) => {
                let c = self.cell_at(n, "item");
                let t = self.of(c);
                let out = self.fresh(t);
                let end = self.b.label();
                for (k, it) in its.iter_mut().enumerate() {
                    let (next, done) = (self.b.label(), self.b.label());
                    let k = k as u64;
                    self.b
                        .branch(Bin::Ne, U64, Src::R(*which), Src::K(k), true, next);
                    let v = self.step(it, done, at)?;
                    self.merge(c, v.t, "a value", at)?;
                    let v = self.coerce(&v, self.of(c), at);
                    self.hold(&out, &v);
                    self.b.jump(end);
                    self.b.mark(done);
                    self.b.set(*which, Src::K(k + 1));
                    self.b.mark(next);
                }
                self.b.jump(stop);
                self.b.mark(end);
                Ok(Value {
                    t,
                    p: out.into_iter().map(Src::R).collect(),
                })
            }
            Tool::Slice {
                it,
                i,
                want,
                end,
                by,
            } => {
                let again = self.b.label();
                self.b.mark(again);
                self.b
                    .branch(Bin::Lt, U64, Src::R(*want), *end, false, stop);
                let v = self.step(it, stop, at)?;
                let now = self.b.reg(U64);
                self.b.set(now, Src::R(*i));
                let next = self.b.bin(Bin::Add, U64, Src::R(*i), one);
                self.b.set(*i, next);
                self.b
                    .branch(Bin::Ne, U64, Src::R(now), Src::R(*want), true, again);
                let next = self.b.bin(Bin::Add, U64, Src::R(*want), *by);
                self.b.set(*want, next);
                Ok(v)
            }
            Tool::Cycle(v, i) => {
                let n = self.length(v);
                self.b.branch(Bin::Eq, U64, n, zero, true, stop);
                let fine = self.b.label();
                self.b.branch(Bin::Lt, U64, Src::R(*i), n, true, fine);
                self.b.set(*i, zero);
                self.b.mark(fine);
                let x = self.nth(v, Src::R(*i));
                let next = self.b.bin(Bin::Add, U64, Src::R(*i), one);
                self.b.set(*i, next);
                Ok(x)
            }
            Tool::Repeat(v, left) => {
                if let Some(n) = left {
                    let left = Src::R(*n);
                    self.b.branch(Bin::Eq, U64, left, zero, true, stop);
                    let less = self.b.bin(Bin::Sub, U64, left, one);
                    self.b.set(*n, less);
                }
                Ok(v.clone())
            }
            Tool::While(f, it) => {
                let v = self.step(it, stop, at)?;
                let v = self.keep(&v);
                self.holds(f, &v, false, stop)?;
                Ok(v)
            }
            Tool::Until(f, it, on) => {
                let (again, fine) = (self.b.label(), self.b.label());
                self.b.mark(again);
                let v = self.step(it, stop, at)?;
                let v = self.keep(&v);
                self.b.branch(Bin::Ne, I64, Src::R(*on), zero, true, fine);
                self.holds(f, &v, true, again)?;
                self.b.set(*on, one);
                self.b.mark(fine);
                Ok(v)
            }
            Tool::Sums {
                f,
                it,
                now,
                on,
                first,
                n,
            } => {
                let c = self.cell_at(n, "sum");
                let (add, end) = (self.b.label(), self.b.label());
                let set = |p: &mut Self, v: &Value| -> Result<()> {
                    p.merge(c, v.t, "a value", at)?;
                    let v = p.coerce(v, now.t, at);
                    for (d, s) in now.p.iter().zip(&v.p) {
                        if let Src::R(d) = d {
                            p.b.set(*d, *s);
                        }
                    }
                    Ok(())
                };
                let begun = Src::R(*on);
                let v = match first {
                    Some(v) => {
                        self.b.branch(Bin::Ne, I64, begun, zero, true, add);
                        set(self, v)?;
                        self.b.set(*on, one);
                        self.b.jump(end);
                        self.b.mark(add);
                        self.step(it, stop, at)?
                    }
                    None => {
                        let v = self.step(it, stop, at)?;
                        let v = self.keep(&v);
                        self.b.branch(Bin::Ne, I64, begun, zero, true, add);
                        set(self, &v)?;
                        self.b.set(*on, one);
                        self.b.jump(end);
                        self.b.mark(add);
                        v
                    }
                };
                let v = match f {
                    Some(f) => self.apply(f, &[now.clone(), v])?,
                    None => self.arith("+", now, &v, at, n)?,
                };
                set(self, &v)?;
                self.b.mark(end);
                Ok(self.keep(now))
            }
            Tool::Longest {
                lists,
                i,
                most,
                fill,
                n,
            } => {
                let now = Src::R(*i);
                self.b.branch(Bin::Lt, U64, now, *most, false, stop);
                let mut items = Vec::new();
                for (v, x) in lists {
                    let c = self.cell_at(x, "or nothing");
                    let t = self.of(c);
                    let out = self.fresh(t);
                    let end = self.b.label();
                    self.merge(c, fill.t, "a value", at)?;
                    let none = self.coerce(fill, t, at);
                    self.hold(&out, &none);
                    let len = self.length(v);
                    self.b.branch(Bin::Ge, U64, now, len, true, end);
                    let x = self.element(v, now);
                    self.merge(c, x.t, "a value", at)?;
                    let x = self.coerce(&x, t, at);
                    self.hold(&out, &x);
                    self.b.mark(end);
                    items.push(Value {
                        t,
                        p: out.into_iter().map(Src::R).collect(),
                    });
                }
                let next = self.b.bin(Bin::Add, U64, now, one);
                self.b.set(*i, next);
                Ok(self.pack(n, &items))
            }
            Tool::Star(f, it) => {
                let v = self.step(it, stop, at)?;
                let types = self.elements(v.t);
                if !matches!(v.t, T::Tuple(_) | T::Any) {
                    return self.wrong(at, "tuples of one length", v.t);
                }
                let (mut args, mut i) = (Vec::new(), 0);
                for t in types {
                    let len = self.parts(t).len();
                    args.push(Value::new(t, &cut(&v, i, len)));
                    i += len;
                }
                if v.t == T::Any {
                    return Ok(v);
                }
                self.apply(f, &args)
            }
        }
    }
}
