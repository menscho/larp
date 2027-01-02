//! Loops and everything that yields one value after another.
use super::iters::Tool;
use super::*;

pub enum Iter<'a> {
    /// The next value, and either its end or the number of values left.
    Range {
        i: Reg,
        end: Src,
        by: Src,
        left: Option<Reg>,
    },
    List {
        v: Value,
        i: Reg,
    },
    /// The index behind the next element.
    Back {
        v: Value,
        i: Reg,
    },
    /// Live entries: 0 keys, 1 values, 2 both.
    Dict {
        d: Value,
        i: Reg,
        live: Src,
        what: u64,
    },
    Count {
        i: Reg,
        it: Box<Self>,
    },
    Zip(Vec<Self>, &'a Node<'a>),
    /// The columns of a list of rows.
    Turn {
        v: Value,
        i: Reg,
        n: Src,
    },
    /// A generator, whose names live in a scope of their own.
    Gen {
        it: Box<Self>,
        item: &'a Node<'a>,
        clauses: &'a [Node<'a>],
        names: HashMap<&'a str, usize>,
    },
    Map {
        f: &'a Node<'a>,
        of: Vec<Self>,
    },
    /// The values for which the answer is `keep`.
    Filter {
        f: &'a Node<'a>,
        it: Box<Self>,
        keep: bool,
    },
    Lines(T),
    Tool(Box<Tool<'a>>),
}

impl<'a> Plain<'a> {
    pub fn start(&mut self, v: Src) -> Reg {
        let i = self.b.reg(I64);
        self.b.set(i, v);
        i
    }
    pub fn range_of(&mut self, args: &'a [Node<'a>], n: &'a Node<'a>) -> Result<[Src; 3]> {
        let mut all = Vec::new();
        for x in args {
            let v = self.whole(x)?;
            all.push(self.keep(&v).p[0]);
        }
        match all[..] {
            [end] => Ok([Src::K(0), end, Src::K(1)]),
            [from, end] => Ok([from, end, Src::K(1)]),
            [from, end, by] => {
                self.check(Bin::Ne, I64, by, Src::K(0), "R_VALUE", n.span);
                Ok([from, end, by])
            }
            _ => Err(n.span.err("E_ARGS", "range takes one to three numbers")),
        }
    }
    fn ranged(&mut self, [from, end, by]: [Src; 3]) -> Iter<'a> {
        let left = if matches!(by, Src::K(1 | u64::MAX)) {
            None
        } else {
            let n = self.count_of(from, end, by);
            Some(self.start(n))
        };
        let i = self.start(from);
        Iter::Range { i, end, by, left }
    }
    /// How many values a range has.
    pub fn count_of(&mut self, from: Src, end: Src, by: Src) -> Src {
        let d = self.b.reg(U64);
        let done = self.b.label();
        self.b.set(d, Src::K(0));
        let side = |p: &mut Self, up: bool| {
            let (lo, hi) = if up { (from, end) } else { (end, from) };
            p.b.branch(Bin::Ge, I64, lo, hi, true, done);
            let room = p.b.bin(Bin::Sub, U64, hi, lo);
            let room = p.b.bin(Bin::Sub, U64, room, Src::K(1));
            let size = if up {
                by
            } else {
                p.b.bin(Bin::Sub, U64, Src::K(0), by)
            };
            let n = p.b.bin(Bin::Div, U64, room, size);
            let n = p.b.bin(Bin::Add, U64, n, Src::K(1));
            p.b.set(d, n);
        };
        match by {
            Src::K(k) => side(self, k as i64 > 0),
            Src::R(_) => {
                let down = self.b.label();
                self.b.branch(Bin::Lt, I64, by, Src::K(0), true, down);
                side(self, true);
                self.b.jump(done);
                self.b.mark(down);
                side(self, false);
            }
        }
        self.b.mark(done);
        Src::R(d)
    }
    pub fn open(&mut self, n: &'a Node<'a>) -> Result<Iter<'a>> {
        if let Ok(("gen", [item, first, clauses @ ..])) = n.call()
            && let Ok(("for", [target, source])) = first.call()
            && !clauses.iter().any(|c| matches!(c.call(), Ok(("for", _))))
        {
            let it = Box::new(self.open(source)?);
            let names = self.names(target);
            let clauses = {
                let all = n.list()?;
                &all[2..]
            };
            return Ok(Iter::Gen {
                it,
                item,
                clauses,
                names,
            });
        }
        if let Ok(("call", [f, args @ ..])) = n.call() {
            if let Some(name) = self.path(f) {
                match (name.as_str(), args) {
                    ("range", _) => {
                        let all = self.range_of(args, n)?;
                        return Ok(self.ranged(all));
                    }
                    ("enumerate", [x, rest @ ..]) => {
                        let it = Box::new(self.open(x)?);
                        let from = match rest {
                            [] => Src::K(0),
                            [v, ..] => {
                                let v = v
                                    .call()
                                    .ok()
                                    .filter(|c| c.0 == "named")
                                    .map_or(v, |c| &c.1[1]);
                                self.whole(v)?.p[0]
                            }
                        };
                        let i = self.start(from);
                        return Ok(Iter::Count { i, it });
                    }
                    ("zip", [x]) if matches!(x.call(), Ok(("*", [_]))) => {
                        let v = self.load_at(&x.call()?.1[0])?;
                        let v = self.list_of(&v, x.span)?;
                        let v = self.keep(&v);
                        let n = self.lib("_least", std::slice::from_ref(&v), x.span)?.p[0];
                        let i = self.start(Src::K(0));
                        return Ok(Iter::Turn { v, i, n });
                    }
                    ("zip", args)
                        if !args
                            .iter()
                            .any(|a| matches!(a.call(), Ok(("*", [_]) | ("named", _)))) =>
                    {
                        let mut all = Vec::new();
                        for x in args {
                            all.push(self.open(x)?);
                        }
                        return Ok(Iter::Zip(all, n));
                    }
                    ("map", [f, rest @ ..]) => {
                        let mut of = Vec::new();
                        for x in rest {
                            of.push(self.open(x)?);
                        }
                        return Ok(Iter::Map { f, of });
                    }
                    ("filter", [f, x]) => {
                        let it = Box::new(self.open(x)?);
                        let keep = true;
                        return Ok(Iter::Filter { f, it, keep });
                    }
                    ("iter", [x]) => return self.open(x),
                    ("reversed", [x]) => return self.backwards(x),
                    ("open" | "sys.stdin.readlines" | "sys.stdin.buffer.readlines", _) => {
                        return Ok(Iter::Lines(self.stream(f, args)));
                    }
                    ("zip" | "enumerate" | "map" | "filter" | "iter" | "reversed", _) => {
                        return self.plain(n, "this call is not supported with these arguments");
                    }
                    _ => {}
                }
                if let Some(tool) = name.strip_prefix("itertools.") {
                    return self.tool(tool, args, n);
                }
            }
            if let (Ok((".", [x, name])), []) = (f.call(), args)
                && let Some(what) = ["keys", "values", "items"].iter().position(|s| name.is(s))
            {
                let d = self.load_at(x)?;
                return self.entries(&d, what as u64, n.span);
            }
        }
        if let Some(name) = self.path(n)
            && matches!(name.as_str(), "sys.stdin" | "sys.stdin.buffer")
        {
            return Ok(Iter::Lines(self.stream(n, &[])));
        }
        let v = self.load_at(n)?;
        self.over(&v, n.span)
    }
    pub fn entries(&mut self, d: &Value, what: u64, at: Span) -> Result<Iter<'a>> {
        if !matches!(d.t, T::Dict(..) | T::Any) {
            return Err(at.err("E_TYPE", format!("expected dict, found {}", self.show(d.t))));
        }
        let d = self.keep(d);
        let (i, live) = (self.start(Src::K(0)), self.length(&d));
        Ok(Iter::Dict { d, i, live, what })
    }
    pub fn over(&mut self, v: &Value, at: Span) -> Result<Iter<'a>> {
        let v = self.solo(v, mix::STR | mix::BYTES, "R_TYPE", at);
        let v = self.keep(&v);
        Ok(match v.t {
            T::Dict(..) => return self.entries(&v, 0, at),
            T::Set(_) => {
                let (i, live) = (self.start(Src::K(0)), self.length(&v));
                let what = 0;
                Iter::Dict {
                    d: v,
                    i,
                    live,
                    what,
                }
            }
            T::List(_) | T::Str | T::Bytes | T::Any => {
                let i = self.start(Src::K(0));
                Iter::List { v, i }
            }
            T::Tuple(_) | T::Row(_) | T::Fixed(_) => {
                let v = self.list_of(&v, at)?;
                let i = self.start(Src::K(0));
                Iter::List { v, i }
            }
            t => {
                let text = format!("{} has no elements to go through", self.show(t));
                return Err(at.err("E_TYPE", text));
            }
        })
    }
    fn backwards(&mut self, x: &'a Node<'a>) -> Result<Iter<'a>> {
        if let Ok(("call", [f, args @ ..])) = x.call()
            && self.path(f).is_some_and(|s| s == "range")
        {
            let [from, end, by] = self.range_of(args, x)?;
            let n = self.count_of(from, end, by);
            let last = self.b.bin(Bin::Sub, U64, n, Src::K(1));
            let last = self.b.bin(Bin::Mul, U64, last, by);
            let last = self.b.bin(Bin::Add, U64, from, last);
            let by = self.b.bin(Bin::Sub, U64, Src::K(0), by);
            let (i, left) = (self.start(last), Some(self.start(n)));
            return Ok(Iter::Range {
                i,
                end: Src::K(0),
                by,
                left,
            });
        }
        let plain = matches!(x.call(), Ok(("call" | "gen", _)));
        let v = if plain {
            self.collect(x)?
        } else {
            self.load_at(x)?
        };
        let v = match v.t {
            T::Str | T::Bytes => self.keep(&v),
            _ => {
                let v = self.list_of(&v, x.span)?;
                self.keep(&v)
            }
        };
        let n = self.length(&v);
        let i = self.start(n);
        Ok(Iter::Back { v, i })
    }
    /// The element at a position of a list or a text.
    pub fn nth(&mut self, v: &Value, i: Src) -> Value {
        match v.t {
            T::Str => {
                let p = self.b.bin(Bin::Add, U64, v.p[0], i);
                Value::new(T::Str, &[p, Src::K(1)])
            }
            T::Bytes => {
                let c = self.b.load(Ty::U(8), v.p[0], i);
                Value::new(T::Int, &[c])
            }
            _ => self.element(v, i),
        }
    }
    /// Take the next value, or go to `stop` when there is none.
    pub fn step(&mut self, it: &mut Iter<'a>, stop: u32, at: Span) -> Result<Value> {
        let one = Src::K(1);
        match it {
            Iter::Range { i, end, by, left } => {
                let now = Src::R(*i);
                match left {
                    None => {
                        let op = if *by == one { Bin::Lt } else { Bin::Gt };
                        self.b.branch(op, I64, now, *end, false, stop);
                    }
                    Some(n) => {
                        let left = Src::R(*n);
                        self.b.branch(Bin::Eq, U64, left, Src::K(0), true, stop);
                        let less = self.b.bin(Bin::Sub, U64, left, one);
                        self.b.set(*n, less);
                    }
                }
                let v = self.b.reg(I64);
                self.b.set(v, now);
                // Past the last value the sum may not fit, and nobody needs it.
                let last = self.b.label();
                if left.is_some() {
                    self.b.branch(Bin::Adds, I64, now, *by, false, last);
                }
                let next = self.b.bin(Bin::Add, I64, now, *by);
                self.b.set(*i, next);
                self.b.mark(last);
                Ok(Value::new(T::Int, &[Src::R(v)]))
            }
            Iter::List { v, i } => {
                let n = self.length(v);
                self.b.branch(Bin::Lt, U64, Src::R(*i), n, false, stop);
                let x = self.nth(v, Src::R(*i));
                let next = self.b.bin(Bin::Add, U64, Src::R(*i), one);
                self.b.set(*i, next);
                Ok(x)
            }
            Iter::Back { v, i } => {
                self.b
                    .branch(Bin::Eq, U64, Src::R(*i), Src::K(0), true, stop);
                let next = self.b.bin(Bin::Sub, U64, Src::R(*i), one);
                self.b.set(*i, next);
                Ok(self.nth(v, next))
            }
            Iter::Dict { d, i, live, what } => {
                if d.t == T::Any {
                    self.b.jump(stop);
                    let any = Value::new(T::Any, &[Src::K(0)]);
                    return Ok(any);
                }
                let again = self.b.label();
                let now = self.length(d);
                self.limit(Bin::Eq, U64, now, *live, "R_CHANGED", at);
                self.b.mark(again);
                let hashes = self.column(d, 2);
                let n = self.length(&hashes);
                self.b.branch(Bin::Lt, U64, Src::R(*i), n, false, stop);
                let e = self.b.reg(I64);
                self.b.set(e, Src::R(*i));
                let e = Src::R(e);
                let next = self.b.bin(Bin::Add, U64, e, one);
                self.b.set(*i, next);
                let h = self.element(&hashes, e);
                self.b.branch(Bin::Lt, I64, h.p[0], Src::K(0), true, again);
                let mut all = Vec::new();
                for k in 0..2 {
                    if *what == k || *what == 2 {
                        let list = self.column(d, k);
                        all.push(self.element(&list, e));
                    }
                }
                if all.len() == 1 {
                    return Ok(all.remove(0));
                }
                let key = self.spot(at, "entry key");
                let value = self.spot(at, "entry value");
                Ok(self.pair([key, value], &all, at))
            }
            Iter::Count { i, it } => {
                let v = self.step(it, stop, at)?;
                let k = self.b.reg(I64);
                self.b.set(k, Src::R(*i));
                let next = self.b.bin(Bin::Add, I64, Src::R(*i), one);
                self.b.set(*i, next);
                let k = Value::new(T::Int, &[Src::R(k)]);
                let cells = [self.spot(at, "count"), self.spot(at, "counted")];
                Ok(self.pair(cells, &[k, v], at))
            }
            Iter::Zip(all, n) => {
                let mut items = Vec::new();
                for it in all {
                    items.push(self.step(it, stop, at)?);
                }
                Ok(self.pack(n, &items))
            }
            Iter::Turn { v, i, n } => {
                self.b.branch(Bin::Lt, U64, Src::R(*i), *n, false, stop);
                let args = [v.clone(), Value::new(T::Int, &[Src::R(*i)])];
                let r = self.lib("_turn", &args, at)?;
                let next = self.b.bin(Bin::Add, U64, Src::R(*i), one);
                self.b.set(*i, next);
                let T::List(c) = r.t else { return Ok(r) };
                Ok(Value {
                    t: T::Row(c),
                    p: r.p,
                })
            }
            Iter::Map { f, of } => {
                let mut args = Vec::new();
                for it in of {
                    args.push(self.step(it, stop, at)?);
                }
                self.apply(f, &args)
            }
            Iter::Filter { f, it, keep } => {
                let again = self.b.label();
                self.b.mark(again);
                let v = self.step(it, stop, at)?;
                let good = if f.is("None") {
                    v.clone()
                } else {
                    self.apply(f, std::slice::from_ref(&v))?
                };
                let t = self.truth(&good);
                self.b.branch(t.0, t.1, t.2, t.3, !*keep, again);
                Ok(v)
            }
            Iter::Gen {
                it,
                item,
                clauses,
                names,
            } => {
                let again = self.b.label();
                self.b.mark(again);
                let v = self.step(it, stop, at)?;
                self.scopes.push(std::mem::take(names));
                let r = self.chosen(&v, item, clauses, again);
                *names = self.scopes.pop().unwrap();
                r
            }
            Iter::Lines(t) => {
                let like = Value::new(*t, &[Src::K(0); 2]);
                let line = self.lib("_next_line", &[like], at)?;
                self.b
                    .branch(Bin::Eq, U64, line.p[1], Src::K(0), true, stop);
                Ok(line)
            }
            Iter::Tool(tool) => self.step_tool(tool, stop, at),
        }
    }
    /// Two values with the cells of a place in the source.
    fn pair(&mut self, cells: [Cell; 2], all: &[Value], at: Span) -> Value {
        let key = (
            self.me,
            usize::MAX - at.start as usize - cells[0] as usize * (1 << 32),
        );
        let id = match self.groups.get(&key) {
            Some(id) => *id,
            None => {
                self.tuples.push(cells.to_vec());
                let id = self.tuples.len() as u32 - 1;
                self.groups.insert(key, id);
                id
            }
        };
        let mut p = Vec::new();
        for (c, v) in cells.into_iter().zip(all) {
            self.join(c, v.t);
            let t = self.of(c);
            p.extend(self.coerce(v, t, at).p);
        }
        Value { t: T::Tuple(id), p }
    }
    fn chosen(
        &mut self,
        v: &Value,
        item: &'a Node<'a>,
        clauses: &'a [Node<'a>],
        again: u32,
    ) -> Result<Value> {
        self.assign(&clauses[0].call()?.1[0], v)?;
        for c in &clauses[1..] {
            self.cond(&c.call()?.1[0], false, again)?;
        }
        self.expr(item)
    }

    /// New variables for the names in a target.
    pub fn names(&mut self, target: &'a Node<'a>) -> HashMap<&'a str, usize> {
        let (mut own, mut scope) = (BTreeSet::new(), HashMap::default());
        target_names(target, &mut own);
        for name in own {
            let c = self.cell_at(target, name);
            let v = self.var(c, None, false);
            self.known.insert(v);
            scope.insert(name, v);
        }
        scope
    }
    /// Run code for every combination that the clauses of a comprehension allow.
    pub fn clauses(
        &mut self,
        clauses: &'a [Node<'a>],
        f: &mut dyn FnMut(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let Some((first, rest)) = clauses.split_first() else {
            return f(self);
        };
        match first.call()? {
            ("for", [target, source]) => {
                let mut it = self.open(source)?;
                let (head, stop) = (self.b.label(), self.b.label());
                let scope = self.names(target);
                self.scopes.push(scope);
                self.b.mark(head);
                let v = self.step(&mut it, stop, source.span)?;
                let before = self.known.clone();
                let r = self.assign(target, &v).and_then(|()| self.clauses(rest, f));
                self.known = before;
                self.scopes.pop();
                self.b.jump(head);
                self.b.mark(stop);
                r
            }
            (_, args) => {
                let skip = self.b.label();
                self.cond(&args[0], false, skip)?;
                self.clauses(rest, f)?;
                self.b.mark(skip);
                Ok(())
            }
        }
    }
    /// Run code for every value of a source.
    pub fn each(
        &mut self,
        source: &'a Node<'a>,
        f: &mut dyn FnMut(&mut Self, &Value) -> Result<()>,
    ) -> Result<()> {
        if let Ok(("gen" | "listcomp", [item, clauses @ ..])) = source.call() {
            return self.clauses(clauses, &mut |p| {
                let v = p.expr(item)?;
                f(p, &v)
            });
        }
        let it = self.open(source)?;
        self.drain(it, source.span, f)
    }
    /// The same for code that cannot change a list.
    pub fn every(
        &mut self,
        source: &'a Node<'a>,
        f: &mut dyn FnMut(&mut Self, &Value) -> Result<()>,
    ) -> Result<()> {
        if !matches!(source.call(), Ok(("slice", _))) {
            return self.each(source, f);
        }
        let v = self.glance(source)?;
        let it = self.over(&v, source.span)?;
        self.drain(it, source.span, f)
    }
    pub fn drain(
        &mut self,
        mut it: Iter<'a>,
        at: Span,
        f: &mut dyn FnMut(&mut Self, &Value) -> Result<()>,
    ) -> Result<()> {
        let (head, stop) = (self.b.label(), self.b.label());
        self.b.mark(head);
        let v = self.step(&mut it, stop, at)?;
        let before = self.known.clone();
        f(self, &v)?;
        self.known = before;
        self.b.jump(head);
        self.b.mark(stop);
        Ok(())
    }
    pub fn is_range(&self, n: &Node) -> bool {
        matches!(n.call(), Ok(("call", [f, ..]))
            if f.is("range") && self.builtin("range"))
    }
    /// A new list with the values of a source.
    pub fn collect(&mut self, n: &'a Node<'a>) -> Result<Value> {
        let c = self.cell_at(n, "all");
        if !matches!(n.call(), Ok(("call" | "gen" | "listcomp", _))) {
            let v = self.glance(n)?;
            let v = self.unwrap(&v, n.span);
            if let T::List(from) = v.t {
                self.pour(c, from, n.span)?;
                let list = self.empty(T::List(c), 0);
                self.lib("_extend", &[list.clone(), v], n.span)?;
                return Ok(list);
            }
            let list = self.empty(T::List(c), 0);
            let it = self.over(&v, n.span)?;
            self.drain(it, n.span, &mut |p, v| p.append(&list, v, n.span))?;
            return Ok(list);
        }
        let list = self.empty(T::List(c), 0);
        if self.is_range(n) {
            let all = self.range_of(&n.call()?.1[1..], n)?;
            self.merge(c, T::Int, "an element", n.span)?;
            let room = self.count_of(all[0], all[1], all[2]);
            self.reserve(&list, room)?;
            let it = self.ranged(all);
            self.drain(it, n.span, &mut |p, v| p.append(&list, v, n.span))?;
            return Ok(list);
        }
        self.each(n, &mut |p, v| p.append(&list, v, n.span))?;
        Ok(list)
    }
}
