//! Names and calls: functions of the program, of the library and built-in ones.
use super::*;

const MODULES: &[&str] = &[
    "sys",
    "math",
    "collections",
    "heapq",
    "functools",
    "binascii",
    "bisect",
    "itertools",
    "operator",
    "re",
    "typing",
    "string",
    "zlib",
];

/// What a bare name means, with its module. An import of these may be missing.
const BUILTINS: &[(&str, &str)] = &[
    (
        "",
        "abs all any ascii bin bool bytearray bytes chr dict divmod enumerate exit filter float format",
    ),
    (
        "",
        "frozenset hex input int isinstance iter len list map max min next oct open ord pow",
    ),
    (
        "",
        "print quit range repr reversed round set sorted str sum tuple u64 zip",
    ),
    ("collections.", "deque defaultdict Counter OrderedDict"),
    ("heapq.", "heappush heappop heapify heappushpop heapreplace"),
    ("math.", "gcd lcm isqrt"),
    ("bisect.", "bisect_left bisect_right insort"),
    ("functools.", "reduce"),
    ("itertools.", "permutations combinations product"),
];

/// Functions of math on one and on two floats, by their names in the library.
const MATHS: &[&str] = &[
    "_exp", "_expm1", "_log", "_log2", "_log10", "_log1p", "_cbrt", "_sin", "_cos", "_tan",
    "_asin", "_acos", "_atan", "_sinh", "_cosh", "_tanh", "_degrees", "_radians", "_ulp",
];
const MATHS2: &[&str] = &[
    "_pow",
    "_atan2",
    "_hypot",
    "_fmod",
    "_remainder",
    "_copysign",
];

const F64: Ty = Ty::F(64);

/// The arguments with and without a name.
fn split<'a>(args: &'a [Node<'a>]) -> (Vec<&'a Node<'a>>, Vec<(&'a str, &'a Node<'a>)>) {
    let (mut all, mut named) = (Vec::new(), Vec::new());
    for a in args {
        match a.call() {
            Ok(("named", [name, v])) => named.push((name.atom().unwrap_or(""), v)),
            _ => all.push(a),
        }
    }
    (all, named)
}
fn take<'a>(named: &[(&'a str, &'a Node<'a>)], name: &str) -> Option<&'a Node<'a>> {
    named.iter().find(|n| n.0 == name).map(|n| n.1)
}

fn in_maths(all: &[&'static str], name: &str) -> Option<&'static str> {
    let name = name.strip_prefix("math.")?;
    all.iter().copied().find(|s| s[1..] == *name)
}
/// The number of a pattern and its method, as in re:3.match.
fn pattern_path(name: &str) -> Option<(usize, &str)> {
    let (i, name) = name.strip_prefix("re:")?.split_once('.')?;
    Some((i.parse().ok()?, name))
}
fn operator(name: &str) -> Option<&'static str> {
    Some(match name.strip_prefix("operator.")? {
        "add" | "concat" | "iadd" => "+",
        "sub" => "-",
        "mul" | "imul" => "*",
        "floordiv" => "//",
        "truediv" => "/",
        "mod" => "%",
        "and_" => "&",
        "or_" | "ior" => "|",
        "xor" | "ixor" => "^",
        _ => return None,
    })
}

impl<'a> Plain<'a> {
    // Names.
    /// The function that a name belongs to as a variable.
    pub fn owner(&self, name: &str) -> Option<usize> {
        let mut f = Some(self.me);
        while let Some(k) = f
            && !self.insts[k].own.contains(name)
        {
            f = self.insts[k].parent;
        }
        f
    }
    pub fn callee(&self, name: &'a str) -> Option<usize> {
        let mut f = Some(self.me);
        while let Some(k) = f {
            if let Some(i) = self.functions.get(&(k, name)) {
                return Some(*i);
            }
            f = self.insts[k].parent;
        }
        None
    }
    pub fn builtin(&self, name: &str) -> bool {
        BUILTINS
            .iter()
            .any(|(_, all)| all.split(' ').any(|s| s == name))
    }
    /// The full name of something that is not part of the program.
    pub fn path(&self, n: &Node<'a>) -> Option<String> {
        if let Ok((".", [m, name])) = n.call() {
            let m = self.path(m)?;
            let module = MODULES.contains(&m.as_str())
                || m.starts_with("sys.std")
                || m == "itertools.chain"
                || m.starts_with("re:");
            return module.then(|| format!("{m}.{}", name.atom().unwrap_or("")));
        }
        let s = n.atom().ok()?;
        if self.scopes.iter().any(|all| all.contains_key(s)) && self.owner(s).is_none() {
            return None;
        }
        let owner = self.owner(s).unwrap_or(usize::MAX);
        if let Some(full) = self.aliases.get(&(owner, s)) {
            return Some(full.clone());
        }
        if owner != usize::MAX || self.callee(s).is_some() {
            return None;
        }
        if MODULES.contains(&s) {
            return Some(s.into());
        }
        let of = |all: &&(&str, &str)| all.1.split(' ').any(|t| t == s);
        BUILTINS.iter().find(of).map(|m| format!("{}{s}", m.0))
    }
    /// Remember a name for a function or stream, which are not values.
    pub fn rename(&mut self, target: &'a Node<'a>, value: &'a Node<'a>) -> bool {
        let Ok(name) = target.atom() else {
            return false;
        };
        match self.compiled(value) {
            Err(e) => {
                self.errors.push(e);
                return true;
            }
            Ok(Some(i)) => {
                let owner = self.owner(name).unwrap_or(self.me);
                let full = format!("re:{i}");
                let old = self.aliases.insert((owner, name), full.clone());
                if old.is_some_and(|s| s != full) {
                    let text = "a name can only stand for one pattern";
                    self.errors.push(value.span.err("E_PLAIN", text));
                }
                return true;
            }
            Ok(None) => {}
        }
        let Some(full) = self.path(value) else {
            return false;
        };
        let value = matches!(
            full.split_once('.'),
            Some(("math", "pi" | "e" | "tau" | "inf" | "nan")) | Some(("string", _))
        );
        if value || matches!(full.as_str(), "sys.argv" | "sys.maxsize" | "math.isqrt") {
            return full == "math.isqrt";
        }
        if let Some(f) = self.owner(name) {
            self.aliases.insert((f, name), full);
        }
        true
    }
    pub fn import(&mut self, text: &'a str, n: &Node) -> Result<()> {
        let (modules, names) = match n.call()?.0 {
            "from" => text.split_once(" import").unwrap_or((text, "")),
            _ => (text, ""),
        };
        for m in modules.split(',') {
            let mut words = m.split_whitespace();
            let name = words.next().unwrap_or("");
            if !MODULES.contains(&name) && name != "__future__" {
                let text = format!("no module '{name}', there are {}", MODULES.join(", "));
                return Err(n.span.err("E_IMPORT", text));
            }
            if let Some(short) = words.nth(1) {
                self.aliases.insert((usize::MAX, short), name.into());
            }
        }
        let module = modules.trim();
        if matches!(module, "typing" | "__future__") {
            return Ok(());
        }
        let names = names.trim_matches(|c: char| c.is_whitespace() || "()".contains(c));
        if names == "*" && module == "itertools" {
            for name in iters::NAMES.split_whitespace() {
                let full = format!("itertools.{name}");
                self.aliases.insert((usize::MAX, name), full);
            }
        }
        for one in names
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "*")
        {
            let mut words = one.split_whitespace();
            let name = words.next().unwrap_or("");
            let short = words.nth(1).unwrap_or(name);
            self.aliases
                .insert((usize::MAX, short), format!("{module}.{name}"));
        }
        Ok(())
    }

    // Calls of compiled functions.
    /// The storage and the type of a value that belongs to a definition.
    fn hidden(&mut self, n: &'a Node<'a>, cell: Option<Cell>) -> (Cell, u32) {
        let key = std::ptr::from_ref(n) as usize;
        let c = cell.unwrap_or_else(|| match self.named.get(&(0, key, "default")) {
            Some(c) => *c,
            None => {
                let c = self.cell(T::Any);
                self.named.insert((0, key, "default"), c);
                c
            }
        });
        if let Some(at) = self.defaults.get(&key) {
            return (c, *at);
        }
        let at = self.storage;
        let n = self.parts(self.of(c)).len() as u32;
        self.storage += 8 * n.max(1);
        self.defaults.insert(key, at);
        (c, at)
    }
    fn simple(n: &Node) -> bool {
        match n.call() {
            Ok(("neg", [n])) => Self::simple(n),
            Ok(("tuple", items)) => items.iter().all(Self::simple),
            Ok(_) => false,
            Err(_) => match n.atom() {
                Ok(s) => s.as_bytes()[0].is_ascii_digit() || matches!(s, "None" | "True" | "False"),
                Err(_) => true,
            },
        }
    }
    /// Evaluate what a definition owns: objects as defaults, and its results.
    pub fn defaults(&mut self, name: &'a str, params: &'a Node<'a>) -> Result<()> {
        for p in params.list()? {
            let default = &p.list()?[2];
            if Self::simple(default) || default.is("_") {
                continue;
            }
            let v = self.expr(default)?;
            let (c, at) = self.hidden(default, None);
            self.merge(c, v.t, "the default", default.span)?;
            let v = self.coerce(&v, self.of(c), default.span);
            self.put_hidden(at, &v);
        }
        let Some(f) = self.functions.get(&(self.me, name)).copied() else {
            return Ok(());
        };
        if self.insts[f].cached {
            let (t, at) = self.results(f)?;
            let d = self.empty(t, 0);
            self.put_hidden(at, &d);
        }
        Ok(())
    }
    fn put_hidden(&mut self, at: u32, v: &Value) {
        let base = self.word(at.into());
        for (i, s) in v.p.iter().enumerate() {
            self.b.store(U64, base, Src::K(i as u64), *s);
        }
    }
    fn get_hidden(&mut self, at: u32, t: T) -> Value {
        let base = self.word(at.into());
        let mut p = Vec::new();
        for (i, ty) in self.parts(t).into_iter().enumerate() {
            p.push(self.load_word(ty, base, Src::K(i as u64)));
        }
        Value { t, p }
    }
    /// The dict with the results of a cached function.
    fn results(&mut self, f: usize) -> Result<(T, u32)> {
        let n = &self.insts[f].body[0];
        let key = self.cell_in(f, "cached key");
        let ret = self.insts[f].ret;
        let (_, at) = self.hidden(n, Some(key));
        Ok((T::Dict(key, ret, 0), at))
    }
    fn cell_in(&mut self, f: usize, name: &'a str) -> Cell {
        if let Some(c) = self.named.get(&(f, 0, name)) {
            return *c;
        }
        let c = self.cell(T::Any);
        self.named.insert((f, 0, name), c);
        c
    }
    /// Return at once when the results have the arguments.
    pub fn recall(&mut self, params: &'a [Node<'a>]) -> Result<Value> {
        let mut all = Vec::new();
        for p in params {
            let name = p.list()?[0].atom()?;
            let v = self.find(name).unwrap();
            let v = self.read_var(v, name, p.span);
            all.push(self.keep(&v));
        }
        let key = self.pack(&self.insts[self.me].body[0], &all);
        let (t, at) = self.results(self.me)?;
        let T::Dict(k, ..) = t else { unreachable!() };
        self.merge(k, key.t, "an argument", Span::default())?;
        let d = self.get_hidden(at, t);
        let e = self
            .lib("_find_key", &[d.clone(), key.clone()], Span::default())?
            .p[0];
        let miss = self.b.label();
        self.b.branch(Bin::Lt, I64, e, Src::K(0), true, miss);
        let values = self.column(&d, 1);
        let v = self.element(&values, e);
        self.leave(&v, Span::default())?;
        self.b.mark(miss);
        Ok(key)
    }
    pub fn remember(&mut self, v: &Value, at: Span) -> Result<()> {
        let Some(key) = self.memo.clone() else {
            return Ok(());
        };
        let (t, home) = self.results(self.me)?;
        let d = self.get_hidden(home, t);
        self.set_item(&d, &key, v, at)
    }
    /// Storage that an inner call of the same function would overwrite.
    pub fn owned(&mut self) -> Vec<(u32, u32, bool)> {
        let mut all = Vec::new();
        for name in self.insts[self.me].shared.clone() {
            let Some(v) = self.find(name) else { continue };
            let n = self.parts(self.of(self.vars[v].cell)).len() as u32;
            if let Some(home) = self.vars[v].home {
                all.push((home, n + 1, true));
            }
        }
        for f in 0..self.insts.len() {
            if self.insts[f].parent != Some(self.me) {
                continue;
            }
            if self.insts[f].cached
                && let Ok((_, at)) = self.results(f)
            {
                all.push((at, 1, false));
            }
            for p in self.insts[f].params {
                let Ok([_, _, default]) = p.list() else {
                    continue;
                };
                if !Self::simple(default) && !default.is("_") {
                    let (c, at) = self.hidden(default, None);
                    let n = self.parts(self.of(c)).len() as u32;
                    all.push((at, n, false));
                }
            }
        }
        all
    }

    /// Call a function of the library with an instance for these types.
    pub fn lib(&mut self, name: &'a str, args: &[Value], at: Span) -> Result<Value> {
        if args.iter().any(|v| v.t == T::Any) {
            // The argument never has a value, so nothing finds it.
            let none = if name == "_slot" { 0 } else { u64::MAX };
            return Ok(Value::new(T::Any, &[Src::K(none); 3]));
        }
        let mut key = String::from(name);
        for a in args {
            key.push(',');
            key.push_str(&self.key(a.t));
        }
        let i = match self.instances.get(&key) {
            Some(i) => *i,
            None => {
                let (_, def) = self.library[name].node().call()?;
                let (params, body) = (def[1].list()?, &def[3].list()?[1..]);
                let i = self.declare(name, params, body, None, None);
                self.insts[i].library = true;
                self.insts[i].exact = args.iter().map(|v| v.t).collect();
                self.instances.insert(key, i);
                i
            }
        };
        Ok(self.run(i, args, at))
    }
    fn run(&mut self, i: usize, args: &[Value], at: Span) -> Value {
        let mut out: Vec<Src> = args.iter().flat_map(|v| v.p.iter().copied()).collect();
        self.new_calls.insert((self.me, i));
        if !self.insts[i].library {
            let now = self.sure();
            let old = self.given.entry(i).or_insert_with(|| now.clone());
            let both = &*old & &now;
            self.changed |= both != *old;
            *old = both;
        }
        let of = |p: &Self, i: usize| p.group.get(i).copied().unwrap_or(0);
        let group = of(self, i);
        if group != 0 {
            if let (true, Some(level)) = (group == of(self, self.me), self.level) {
                let level = Src::R(level);
                self.limit(Bin::Ne, U64, level, Src::K(NEST - 1), "R_STACK", at);
                out.push(self.b.bin(Bin::Add, U64, level, Src::K(1)));
            } else {
                out.push(Src::K(0));
            }
        }
        let f = self.reach(i);
        let t = self.of(self.insts[i].ret);
        let t = if t == T::Any { T::None } else { t };
        let d = self.fresh(t);
        self.b.ops.push(Op::Call {
            f,
            args: out.into(),
            d: d.clone().into(),
        });
        let raises = self.throws.contains(&i);
        if raises {
            self.can_raise();
        }
        if raises || !self.insts[i].library {
            if (raises || self.handler().is_some()) && self.caught.insert(i) {
                self.changed = true;
            }
            if self.caught.contains(&i) {
                let e = self.get_static(at::ERROR);
                let to = match self.handler() {
                    Some(to) => to,
                    None => *self.lost.get_or_insert_with(|| self.b.label()),
                };
                if raises && !self.library_code() {
                    // The place in the library says nothing.
                    let fine = self.b.label();
                    self.b.branch(Bin::Eq, U64, e, Src::K(0), true, fine);
                    let trap = self.b.trap("R_TYPE", at.start);
                    self.set_trap(trap);
                    self.b.jump(to);
                    self.b.mark(fine);
                } else {
                    self.b.branch(Bin::Ne, U64, e, Src::K(0), true, to);
                }
            }
        }
        if t == T::None && self.of(self.insts[i].ret) == T::Any {
            // Enough parts for whatever the type turns out to be.
            return Value::new(T::Any, &[Src::K(0); 3]);
        }
        let p = d.into_iter().map(Src::R).collect();
        Value { t, p }
    }
    /// Call a function of the program.
    fn call_user(&mut self, i: usize, args: &'a [Node<'a>], n: &'a Node<'a>) -> Result<Value> {
        let params = self.insts[i].params;
        let name = self.insts[i].name;
        let mut given = vec![None; params.len()];
        let mut next = 0;
        for (k, x) in args.iter().enumerate() {
            let (slot, x) = match x.call() {
                Ok(("named", [id, v])) => {
                    let id = id.atom()?;
                    let slot = params
                        .iter()
                        .position(|p| p.list().is_ok_and(|p| p[0].is(id)));
                    let Some(slot) = slot else {
                        return Err(x
                            .span
                            .err("E_ARGS", format!("{name} has no parameter '{id}'")));
                    };
                    (slot, v)
                }
                Ok(("*" | "**", [_])) => return self.plain(x, "pass the values one by one"),
                _ => {
                    next += 1;
                    (next - 1, x)
                }
            };
            if slot >= given.len() || given[slot].is_some() {
                let text = format!("{name} takes {} arguments", params.len());
                return Err(x.span.err("E_ARGS", text));
            }
            let v = self.expr(x)?;
            let v = args[k + 1..]
                .iter()
                .fold(v, |v, later| self.keep_over(&v, later));
            given[slot] = Some((v, x.span));
        }
        self.call_values(i, given, n.span)
    }
    fn call_values(
        &mut self,
        i: usize,
        given: Vec<Option<(Value, Span)>>,
        at: Span,
    ) -> Result<Value> {
        let params = self.insts[i].params;
        let mut all = Vec::new();
        for (p, v) in params.iter().zip(given) {
            let [name, _, default] = p.list()? else {
                continue;
            };
            let id = name.atom()?;
            let (v, span) = match v {
                Some(v) => v,
                None if default.is("_") => {
                    let text = format!("{} needs '{id}'", self.insts[i].name);
                    return Err(at.err("E_ARGS", text));
                }
                None if Self::simple(default) => (self.expr(default)?, at),
                None => {
                    let (c, home) = self.hidden(default, None);
                    (self.get_hidden(home, self.of(c)), at)
                }
            };
            let c = self.cell_in(i, id);
            self.merge(c, v.t, &format!("parameter '{id}'"), span)?;
            all.push(self.coerce(&v, self.of(c), span));
        }
        Ok(self.run(i, &all, at))
    }
    /// Call something that an argument names: a lambda, a function, a method.
    pub fn apply(&mut self, f: &'a Node<'a>, args: &[Value]) -> Result<Value> {
        if let Ok(("lambda", [params, body])) = f.call() {
            let params = params.list()?;
            if params.len() != args.len() {
                let text = format!("the lambda gets {} values", args.len());
                return Err(f.span.err("E_ARGS", text));
            }
            let mut scope = HashMap::default();
            for (p, v) in params.iter().zip(args) {
                let name = p.list()?[0].atom()?;
                let c = self.cell_at(p, name);
                let var = self.var(c, None, false);
                self.write_var(var, name, v, p.span)?;
                scope.insert(name, var);
            }
            self.scopes.push(scope);
            let v = self.expr(body);
            self.scopes.pop();
            return v;
        }
        if let Ok(name) = f.atom()
            && let Some(i) = self.callee(name)
        {
            let given = args.iter().map(|v| Some((v.clone(), f.span)));
            let mut given: Vec<_> = given.collect();
            let n = self.insts[i].params.len();
            if given.len() > n {
                return Err(f.span.err("E_ARGS", format!("{name} takes {n} arguments")));
            }
            given.resize(n, None);
            return self.call_values(i, given, f.span);
        }
        if let Some(name) = self.path(f) {
            if let (Some((i, name)), [v]) = (pattern_path(&name), args) {
                return self.re_match(i, name, v, f);
            }
            return match args {
                [v] => self.convert(&name, v, f),
                [a, b] if name == "max" || name == "min" => self.better(&name, a, b, f),
                [a, b] if let Some(op) = operator(&name) => self.arith(op, a, b, f.span, f),
                _ => self.plain(f, "this function is not supported here, use a lambda"),
            };
        }
        if let (Ok(("call", [g, keys @ ..])), [v]) = (f.call(), args)
            && self.path(g).is_some_and(|s| s == "operator.itemgetter")
        {
            let v = self.keep(v);
            return match keys {
                [i] => self.index_of(&v, i, f),
                _ => {
                    let all: Result<Vec<_>> =
                        keys.iter().map(|i| self.index_of(&v, i, i)).collect();
                    Ok(self.pack(f, &all?))
                }
            };
        }
        if let Ok((".", [m, name])) = f.call() {
            let name = name.atom()?;
            if let Some((v, rest)) = args.split_first()
                && (m.is("str") || m.is("list") || m.is("dict") || m.is("bytes"))
            {
                if !rest.is_empty() {
                    return self.plain(f, "this function is not supported here, use a lambda");
                }
                return self.method(v, name, &[], f);
            }
            // A method of one object, such as d.get or sep.join.
            let m = self.load_at(m)?;
            if let (T::Dict(..), "get", [key]) = (m.t, name, args) {
                return self.get(&m, key, None, f);
            }
            if let ("append" | "add", [v]) = (name, args) {
                self.add(&m, v, f.span)?;
                return Ok(Value::none());
            }
            if let ("index", T::List(_) | T::Row(_), [v]) = (name, m.t, args) {
                return self.place_in(&m, v, f);
            }
        }
        self.plain(f, "this function is not supported here, use a lambda")
    }

    // Conversions of one value.
    pub fn convert(&mut self, name: &str, v: &Value, n: &'a Node<'a>) -> Result<Value> {
        let at = n.span;
        let v = &if matches!(name, "str" | "repr" | "bool" | "print") {
            v.clone()
        } else {
            self.unwrap(v, at)
        };
        if let T::Mix(_) = v.t
            && !matches!(name, "str" | "repr" | "ascii" | "bool" | "print")
        {
            return self.cases(v, None, "R_TYPE", at, &mut |p, v| p.convert(name, v, n));
        }
        let number = matches!(v.t, T::Int | T::Nat | T::Wide | T::Bool | T::Any);
        let text = matches!(v.t, T::Str | T::Bytes);
        match name {
            "str" => self.text(v, at),
            "repr" | "ascii" => self.repr(v, at),
            "int" if matches!(v.t, T::Nat | T::Wide) => Ok(v.clone()),
            "int" if number => self.as_int(v, at),
            "int" if v.t == T::Float => {
                let (lo, hi) = (-9223372036854775808f64, 9223372036854775808f64);
                self.limit(Bin::Ge, F64, v.p[0], Src::K(lo.to_bits()), "R_OVERFLOW", at);
                self.limit(Bin::Lt, F64, v.p[0], Src::K(hi.to_bits()), "R_OVERFLOW", at);
                let r = self.b.convert(F64, I64, v.p[0]);
                Ok(Value::new(T::Int, &[r]))
            }
            "int" if text && self.wide => {
                let [p, n] = v.p[..] else {
                    return Ok(self.zero(T::Wide));
                };
                let text = Value::new(T::Str, &[p, n]);
                let r = self.lib("_parse_wide", &[text], at)?;
                let p = cut(&r, 0, 3);
                self.check(Bin::Ne, U64, p[0], Src::K(1), "R_VALUE", at);
                self.limit(Bin::Eq, U64, p[0], Src::K(0), "R_OVERFLOW", at);
                Ok(Value::new(T::Wide, &p[1..]))
            }
            "int" if text => self.parse_int(v, Src::K(10), at),
            "u64" if number => Ok(self.coerce(
                &Value {
                    t: if v.t == T::Bool { T::Int } else { v.t },
                    p: v.p.clone(),
                },
                T::Nat,
                at,
            )),
            "u64" if text => {
                let v = self.lib("_strip", &[v.clone(), flag(true), flag(true)], at)?;
                if v.t == T::Any {
                    return Ok(self.zero(T::Nat));
                }
                let [code, bits] = self.b.host(Host::Parse(U64), &[v.p[0], v.p[1]], [U64; 2]);
                self.check(Bin::Ne, U64, code, Src::K(1), "R_VALUE", at);
                self.limit(Bin::Eq, U64, code, Src::K(0), "R_OVERFLOW", at);
                Ok(Value::new(T::Nat, &[bits]))
            }
            "float" if text => {
                let r = self.lib("_parse_float", std::slice::from_ref(v), at)?;
                let [code, v] = r.p[..] else {
                    return Ok(self.zero(T::Float));
                };
                self.check(Bin::Ne, U64, code, Src::K(1), "R_VALUE", at);
                Ok(Value::new(T::Float, &[v]))
            }
            "float" if number || v.t == T::Float => Ok(self.coerce(v, T::Float, at)),
            "bool" => {
                let t = self.truth(v);
                Ok(self.bool(t))
            }
            "len" => match v.t {
                T::Int | T::Nat | T::Wide | T::Float | T::Bool | T::None => {
                    self.wrong(at, "a list or str", v.t)
                }
                _ => {
                    let n = self.length(v);
                    Ok(Value::new(T::Int, &[n]))
                }
            },
            _ if (number || v.t == T::Float) && in_maths(MATHS, name).is_some() => {
                let f = in_maths(MATHS, name).unwrap_or("");
                self.real(f, std::slice::from_ref(v), at)
            }
            "math.fabs" if number => {
                let v = self.coerce(v, T::Float, at);
                self.convert(name, &v, n)
            }
            "math.factorial" if number => {
                let v = self.as_int(v, at)?;
                self.check(Bin::Ge, I64, v.p[0], Src::K(0), "R_VALUE", at);
                self.limit(Bin::Le, I64, v.p[0], Src::K(20), "R_OVERFLOW", at);
                self.lib("_perm", &[v.clone(), v], at)
            }
            "math.modf" | "math.frexp" if number || v.t == T::Float => {
                let v = self.coerce(v, T::Float, at);
                let f = if name == "math.modf" {
                    "_modf"
                } else {
                    "_frexp"
                };
                self.lib(f, &[v], at)
            }
            "abs" | "math.fabs" if v.t == T::Float => {
                let d = self.b.reg(F64);
                let a = v.p[0];
                self.b.ops.push(Op::Un {
                    op: Un::Abs,
                    ty: F64,
                    d,
                    a,
                });
                Ok(Value::new(T::Float, &[Src::R(d)]))
            }
            "abs" if v.t == T::Nat => Ok(v.clone()),
            "abs" if v.t == T::Wide => {
                let minus = self.arith("-", &Self::int(0), v, at, n)?;
                self.better("max", v, &minus, n)
            }
            "abs" if number => {
                let v = self.as_int(v, at)?.p[0];
                self.limit(Bin::Ne, I64, v, Src::K(1 << 63), "R_OVERFLOW", at);
                let r = self.magnitude(v);
                Ok(Value::new(T::Int, &[r]))
            }
            "ord" if text => {
                self.check(Bin::Eq, U64, v.p[1], Src::K(1), "R_VALUE", at);
                let r = self.b.load(Ty::U(8), v.p[0], Src::K(0));
                Ok(Value::new(T::Int, &[r]))
            }
            "chr" if number => {
                let v = self.as_int(v, at)?;
                self.check(Bin::Lt, U64, v.p[0], Src::K(0x11_0000), "R_VALUE", at);
                self.lib("_chr", &[v], at)
            }
            "bin" | "hex" | "oct" if number => {
                let (base, mark) = match name {
                    "bin" => (2, "0b"),
                    "hex" => (16, "0x"),
                    _ => (8, "0o"),
                };
                let v = if v.t == T::Nat {
                    v.clone()
                } else {
                    self.as_int(v, at)?
                };
                let s = self.lib("_base_text", &[v, Self::int(base), flag(false)], at)?;
                let mark = self.literal(mark);
                self.lib("_mark", &[s, mark], at)
            }
            "round" if v.t == T::Float => {
                let v = self.lib("_round", std::slice::from_ref(v), at)?;
                self.convert("int", &v, n)
            }
            "round" | "math.floor" | "math.ceil" | "math.trunc" if number => Ok(v.clone()),
            "math.trunc" => self.convert("int", v, n),
            "math.floor" if v.t == T::Float => {
                let v = self.lib("_floor", std::slice::from_ref(v), at)?;
                self.convert("int", &v, n)
            }
            "math.ceil" if v.t == T::Float => {
                let v = self.negative(v);
                let v = self.lib("_floor", &[v], at)?;
                let v = self.negative(&v);
                self.convert("int", &v, n)
            }
            "math.sqrt" if number || v.t == T::Float => {
                let v = self.coerce(v, T::Float, at);
                Ok(self.square_root(&v, at))
            }
            "math.isqrt" if number => {
                let v = self.as_int(v, at)?;
                self.check(Bin::Ge, I64, v.p[0], Src::K(0), "R_VALUE", at);
                self.lib("_isqrt", &[v], at)
            }
            "math.isinf" | "math.isnan" | "math.isfinite" if number || v.t == T::Float => {
                let v = self.coerce(v, T::Float, at);
                let x = v.p[0];
                let zero = self.b.bin(Bin::Sub, F64, x, x);
                let t = match name {
                    "math.isnan" => (Bin::Ne, F64, x, x),
                    "math.isfinite" => (Bin::Eq, F64, zero, zero),
                    _ => {
                        let odd = self.b.bin(Bin::Ne, F64, zero, zero);
                        let real = self.b.bin(Bin::Eq, F64, x, x);
                        let both = self.b.bin(Bin::And, Ty::Bool, odd, real);
                        (Bin::Ne, Ty::Bool, both, Src::K(0))
                    }
                };
                Ok(self.bool(t))
            }
            "sorted" => {
                let c = self.cell_at(n, "sorted");
                let list = self.empty(T::List(c), 0);
                self.extend(&list, v, at)?;
                self.sort(&list, None, None, n)?;
                Ok(list)
            }
            "sum" | "max" | "min" | "any" | "all" => {
                let list = self.list_of(v, at)?;
                self.fold(name, &list, n)
            }
            "list" | "collections.deque" => {
                let list = self.list_of(v, at)?;
                let other = matches!(list.t, T::List(c) if self.queue(c) || self.array(c));
                if other != (name != "list") {
                    return Err(at.err("E_PLAIN", format!("call {name} with its value here")));
                }
                let len = self.length(&list);
                self.part_of(&list, Src::K(0), len, at)
            }
            "tuple" => self.row(v, at),
            "set" | "frozenset" => {
                let c = self.cell_at(n, "set");
                let set = self.empty(T::Set(c), 0);
                let list = self.list_of(v, at)?;
                if let T::List(k) = list.t {
                    self.merge(c, self.of(k), "an element", at)?;
                    self.lib("_merge_set", &[set.clone(), list], at)?;
                }
                Ok(set)
            }
            "print" => {
                self.print_values(1, std::slice::from_ref(v), at)?;
                Ok(Value::none())
            }
            _ => {
                if self.known_name(name) {
                    let text = format!("{name} does not work for {}", self.show(v.t));
                    return Err(at.err("E_TYPE", text));
                }
                Err(at.err("E_PLAIN", format!("{name} is not supported")))
            }
        }
    }
    fn known_name(&self, name: &str) -> bool {
        self.builtin(name.rsplit('.').next().unwrap_or(name))
    }
    fn negative(&mut self, v: &Value) -> Value {
        let d = self.b.reg(F64);
        let a = v.p[0];
        self.b.ops.push(Op::Un {
            op: Un::Neg,
            ty: F64,
            d,
            a,
        });
        Value::new(v.t, &[Src::R(d)])
    }
    fn parse_int(&mut self, v: &Value, base: Src, at: Span) -> Result<Value> {
        let r = self.lib("_parse_int", &[v.clone(), Value::new(T::Int, &[base])], at)?;
        let [code, v] = r.p[..] else {
            return Ok(Self::int(0));
        };
        self.check(Bin::Ne, U64, code, Src::K(1), "R_VALUE", at);
        self.limit(Bin::Eq, U64, code, Src::K(0), "R_OVERFLOW", at);
        Ok(Value::new(T::Int, &[v]))
    }
    /// A tuple whose length is not known now.
    fn row(&mut self, v: &Value, at: Span) -> Result<Value> {
        let v = &self.peek(v);
        if let T::Tuple(_) | T::Row(_) | T::Any = v.t {
            return Ok(v.clone());
        }
        let list = self.list_of(v, at)?;
        let len = self.length(&list);
        let r = self.part_of(&list, Src::K(0), len, at)?;
        let T::List(c) = r.t else { return Ok(r) };
        Ok(Value {
            t: T::Row(c),
            p: r.p,
        })
    }

    // Folds.
    fn fold(&mut self, name: &str, list: &Value, n: &'a Node<'a>) -> Result<Value> {
        let mut it = self.over(list, n.span)?;
        let (head, stop) = (self.b.label(), self.b.label());
        let mut f = Fold::new(self, name, n);
        self.b.mark(head);
        let v = self.step(&mut it, stop, n.span)?;
        f.take(self, &v, n)?;
        self.b.jump(head);
        self.b.mark(stop);
        f.finish(self, None, n)
    }
    /// The smaller or larger one of two values, the first if they are equal.
    fn better(&mut self, name: &str, a: &Value, b: &Value, n: &'a Node<'a>) -> Result<Value> {
        let c = self.cell_at(n, "best");
        self.merge(c, a.t, "a value", n.span)?;
        self.merge(c, b.t, "a value", n.span)?;
        let t = self.of(c);
        let (x, y) = (self.coerce(a, t, n.span), self.coerce(b, t, n.span));
        if let T::Int | T::Nat = t {
            let op = if name == "min" { Bin::Min } else { Bin::Max };
            let ty = if t == T::Nat { U64 } else { I64 };
            let r = self.b.bin(op, ty, x.p[0], y.p[0]);
            return Ok(Value::new(t, &[r]));
        }
        let out = self.fresh(t);
        self.hold(&out, &x);
        let end = self.b.label();
        let op = if name == "min" { "<" } else { ">" };
        let less = self.compare(op, &y, &x, n.span)?;
        self.b.branch(less.0, less.1, less.2, less.3, false, end);
        self.hold(&out, &y);
        self.b.mark(end);
        Ok(Value {
            t,
            p: out.into_iter().map(Src::R).collect(),
        })
    }
    fn reduce(&mut self, name: &str, args: &'a [Node<'a>], n: &'a Node<'a>) -> Result<Value> {
        let (all, named) = split(args);
        if name == "min" || name == "max" {
            let key = take(&named, "key").filter(|k| !k.is("None"));
            let default = take(&named, "default");
            if let [a, rest @ ..] = &all[..]
                && !rest.is_empty()
                && key.is_none()
            {
                let first = self.load_at(a)?;
                let mut best = rest
                    .iter()
                    .fold(first, |v, later| self.keep_over(&v, later));
                for x in rest {
                    let v = self.load_at(x)?;
                    best = self.better(name, &best, &v, n)?;
                }
                return Ok(best);
            }
            let mut f = Fold::new(self, name, n);
            f.key = key;
            if let [x] = all[..] {
                if key.is_none() {
                    self.every(x, &mut |p, v| f.take(p, v, n))?;
                } else {
                    self.each(x, &mut |p, v| f.take(p, v, n))?;
                }
            } else {
                for x in all {
                    let v = self.load_at(x)?;
                    f.take(self, &v, n)?;
                }
            }
            return f.finish(self, default, n);
        }
        let [x, rest @ ..] = &all[..] else {
            return Err(n.span.err("E_ARGS", format!("{name} takes a list")));
        };
        let mut f = Fold::new(self, name, n);
        let start = match rest.first().copied().or_else(|| take(&named, "start")) {
            Some(x) => self.load_at(x)?,
            None => Self::int(0),
        };
        if name == "sum" {
            f.begin(self, start, n)?;
        }
        self.every(x, &mut |p, v| f.take(p, v, n))?;
        f.finish(self, None, n)
    }

    // Sorting.
    fn sort(
        &mut self,
        list: &Value,
        key: Option<&'a Node<'a>>,
        reverse: Option<&'a Node<'a>>,
        n: &'a Node<'a>,
    ) -> Result<()> {
        let at = n.span;
        let down = match reverse {
            Some(x) => {
                let v = self.expr(x)?;
                let t = self.truth(&v);
                self.bool(t)
            }
            None => flag(false),
        };
        let T::List(c) = list.t else { return Ok(()) };
        let t = self.of(c);
        let key = key.filter(|k| !k.is("None"));
        if let (T::Int | T::Nat, None) = (t, key) {
            self.thicken(c);
            // Equal integers cannot be told apart.
            let data = self.load_word(U64, list.p[0], Src::K(0));
            let len = self.length(list);
            let ty = if t == T::Nat { U64 } else { I64 };
            self.b.host(Host::Sort(ty), &[data, len], []);
            let end = self.b.label();
            self.b
                .branch(Bin::Eq, Ty::Bool, down.p[0], Src::K(0), true, end);
            self.lib("_reverse", std::slice::from_ref(list), at)?;
            self.b.mark(end);
            return Ok(());
        }
        let keys = match key {
            None => list.clone(),
            Some(f) => {
                let c = self.cell_at(n, "keys");
                let keys = self.empty(T::List(c), 0);
                let len = self.length(list);
                self.reserve(&keys, len)?;
                let mut it = self.over(list, at)?;
                let (head, stop) = (self.b.label(), self.b.label());
                self.b.mark(head);
                let v = self.step(&mut it, stop, at)?;
                let k = self.apply(f, &[v])?;
                self.append(&keys, &k, f.span)?;
                self.b.jump(head);
                self.b.mark(stop);
                keys
            }
        };
        let order = self.lib("_order", &[keys, down], at)?;
        self.lib("_arrange", &[list.clone(), order], at)?;
        Ok(())
    }

    // Calls by name.
    pub fn invoke(
        &mut self,
        f: &'a Node<'a>,
        args: &'a [Node<'a>],
        n: &'a Node<'a>,
    ) -> Result<Value> {
        self.ready(f);
        if let Ok(name) = f.atom() {
            if self.library_code() {
                return self.intrinsic(name, args, n);
            }
            if self.path(f).is_none() {
                if let Some(i) = self.callee(name) {
                    return self.call_user(i, args, n);
                }
                if self.kind(name).is_some() {
                    return self.plain(n, "an exception is not a value, use raise");
                }
                if self.find(name).is_some() {
                    return self.plain(f, "functions are not values here, call them by name");
                }
                return Err(f.span.err("E_NAME", format!("unknown function '{name}'")));
            }
        }
        if let Ok((".", [m, name])) = f.call()
            && let Some(i) = self.compiled(m)?
        {
            let args: Vec<_> = args.iter().collect();
            return self.re_method(i, name.atom()?, &args, n);
        }
        if let Some(name) = self.path(f) {
            if let Some((i, name)) = pattern_path(&name) {
                let args: Vec<_> = args.iter().collect();
                return self.re_method(i, name, &args, n);
            }
            if let Some(name) = name.strip_prefix("re.") {
                return self.re_call(name, args, n);
            }
            return self.call_builtin(&name, f, args, n);
        }
        if let Ok((".", [m, name])) = f.call() {
            let name = name.atom()?;
            if let Ok(("call", [g, rest @ ..])) = m.call()
                && self.path(g).is_some_and(|s| s == "open")
            {
                let t = self.stream(g, rest);
                return self.read(t, name, args, n);
            }
            if let (Form::Text(s), "format") = (&m.form, name) {
                return self.format_call(s, args, n);
            }
            if m.is("dict") && name == "fromkeys" {
                return self.keys_dict(args, n);
            }
            if m.is("str") || m.is("list") {
                let v = self.load_at(&args[0])?;
                return self.method(&v, name, &args[1..], n);
            }
            let v = self.load_at(m)?;
            return self.method(&v, name, args, n);
        }
        self.plain(f, "functions are not values here, call them by name")
    }
    fn keys_dict(&mut self, args: &'a [Node<'a>], n: &'a Node<'a>) -> Result<Value> {
        let (k, v) = (self.cell_at(n, "key"), self.cell_at(n, "value"));
        let d = self.empty(T::Dict(k, v, 0), 0);
        let value = match args {
            [_, v] => self.expr(v)?,
            _ => Value::none(),
        };
        let value = self.keep(&value);
        self.each(&args[0], &mut |p, k| p.set_item(&d, k, &value, n.span))?;
        Ok(d)
    }
    fn call_builtin(
        &mut self,
        name: &str,
        f: &'a Node<'a>,
        args: &'a [Node<'a>],
        n: &'a Node<'a>,
    ) -> Result<Value> {
        let span = n.span;
        let (all, named) = split(args);
        match (name, &all[..]) {
            ("print", _) => {
                self.print(&all, &named, n)?;
                Ok(Value::none())
            }
            ("min" | "max" | "sum" | "any" | "all", _) => self.reduce(name, args, n),
            ("range" | "zip" | "map" | "filter" | "enumerate" | "reversed", _) => self.collect(n),
            _ if name.starts_with("itertools.") => self.collect(n),
            ("len", [x]) if self.is_range(x) => {
                let (_, ends) = x.call()?;
                let [from, end, by] = self.range_of(&ends[1..], x)?;
                let n = self.count_of(from, end, by);
                Ok(Value::new(T::Int, &[n]))
            }
            ("sorted", [x]) => {
                let list = self.collect(x)?;
                self.sort(&list, take(&named, "key"), take(&named, "reverse"), n)?;
                Ok(list)
            }
            ("list" | "collections.deque", []) => {
                let c = self.cell_at(n, "");
                if name != "list" {
                    self.queues.insert(c);
                }
                Ok(self.empty(T::List(c), 0))
            }
            ("collections.deque", _) if all.len() > 1 || !named.is_empty() => {
                self.plain(n, "deque has no maxlen here")
            }
            ("list" | "collections.deque", [x]) => {
                let v = self.collect(x)?;
                if let ("collections.deque", T::List(c)) = (name, v.t) {
                    self.queues.insert(c);
                }
                Ok(v)
            }
            ("tuple", []) => Ok(self.pack(n, &[])),
            ("tuple", [x]) => {
                let v = match x.call() {
                    Ok(("call" | "gen" | "listcomp", _)) => self.collect(x)?,
                    _ => self.load_at(x)?,
                };
                self.row(&v, span)
            }
            ("set" | "frozenset", _) => {
                let c = self.cell_at(n, "set");
                let set = self.empty(T::Set(c), 0);
                if let [x] = all[..] {
                    self.each(x, &mut |p, v| p.add(&set, v, span))?;
                }
                Ok(set)
            }
            ("dict" | "collections.OrderedDict", _) => {
                let (k, v) = (self.cell_at(n, "key"), self.cell_at(n, "value"));
                let d = self.empty(T::Dict(k, v, 0), 0);
                if let [x] = all[..] {
                    self.merge_into(&d, x, span)?;
                }
                for (name, x) in named {
                    let key = self.literal(name);
                    let v = self.expr(x)?;
                    self.set_item(&d, &key, &v, x.span)?;
                }
                Ok(d)
            }
            ("collections.defaultdict", []) => {
                let (k, v) = (self.cell_at(n, "key"), self.cell_at(n, "value"));
                Ok(self.empty(T::Dict(k, v, 0), 0))
            }
            ("collections.defaultdict", [make, ..]) => {
                let (k, v) = (self.cell_at(n, "key"), self.cell_at(n, "value"));
                let t = self.made_by(make)?;
                self.merge(v, t, "a value", make.span)?;
                let zeros = [T::Int, T::Float, T::Str, T::Bool, T::None, T::Bytes];
                let kind = zeros.iter().position(|z| *z == t).map_or(1, |i| i + 3);
                Ok(self.empty(T::Dict(k, v, kind as u8), 0))
            }
            ("collections.Counter", _) => {
                let (k, v) = (self.cell_at(n, "key"), self.cell_at(n, "value"));
                self.join(v, T::Int);
                let d = self.empty(T::Dict(k, v, 2), 0);
                if let [x] = all[..] {
                    self.count_into(&d, x, n)?;
                }
                Ok(d)
            }
            ("input", _) => {
                if let [x] = all[..] {
                    let v = self.expr(x)?;
                    let t = self.text(&v, span)?;
                    self.b
                        .host(Host::PutS, &[Src::K(1), t.p[0], t.p[1], Src::K(0)], []);
                }
                let t = self.stream(f, &[]);
                let like = Value::new(t, &[Src::K(0); 2]);
                let line = self.lib("_next_line", &[like], span)?;
                self.check(Bin::Ne, U64, line.p[1], Src::K(0), "R_END", span);
                self.lib("_chomp", &[line], span)
            }
            ("int", []) => Ok(Self::int(0)),
            ("int", [x, base]) => {
                let v = self.load_at(x)?;
                let base = self.whole(base)?.p[0];
                self.parse_int(&v, base, span)
            }
            ("int", [x]) if !named.is_empty() => {
                let v = self.load_at(x)?;
                let base = self.whole(named[0].1)?.p[0];
                self.parse_int(&v, base, span)
            }
            ("str", []) => Ok(self.literal("")),
            ("float", []) => Ok(Value::new(T::Float, &[Src::K(0)])),
            ("bool", []) => Ok(flag(false)),
            ("bytes", [x]) => {
                let v = self.load_at(x)?;
                match v.t {
                    T::Int | T::Nat | T::Bool => self.blank_bytes(&v, span),
                    _ => self.frozen(&v, span),
                }
            }
            ("bytearray", []) => Ok(self.new_array(n, "")),
            ("bytearray", [x]) => {
                let v = self.bytes_from(x)?;
                let list = self.new_array(n, "");
                self.extend(&list, &v, span)?;
                Ok(list)
            }
            ("round", [x, digits]) => {
                let v = self.load_at(x)?;
                let digits = self.digits(digits)?;
                let v = self.solo(&v, mix::NUMBER, "R_TYPE", span);
                self.cases(&v, None, "R_TYPE", span, &mut |p, v| {
                    if v.t != T::Float {
                        return p.as_int(v, span);
                    }
                    let s = p.decimals(v, digits, span)?;
                    p.convert("float", &s, n)
                })
            }
            ("divmod", [a, b]) => {
                let x = self.load_at(a)?;
                let y = self.load_at(b)?;
                let q = self.arith("//", &x, &y, span, f)?;
                let r = self.arith("%", &x, &y, span, f)?;
                Ok(self.pack(n, &[q, r]))
            }
            ("pow", [a, b]) => {
                let x = self.load_at(a)?;
                let y = self.load_at(b)?;
                self.arith("**", &x, &y, span, n)
            }
            ("pow", [a, b, m]) => {
                let (x, y, m) = (self.whole(a)?, self.whole(b)?, self.whole(m)?);
                self.check(Bin::Ne, I64, m.p[0], Src::K(0), "R_ZERO", span);
                // Products must fit, so the modulus is at most 32 bits wide.
                let most = Src::K(3_037_000_500);
                self.limit(Bin::Le, U64, m.p[0], most, "R_OVERFLOW", span);
                self.limit(Bin::Ge, I64, y.p[0], Src::K(0), "R_POWER", span);
                let r = self.floored(true, I64, x.p[0], m.p[0], span);
                let x = Value::new(T::Int, &[r]);
                self.lib("_power", &[x, y, m], span)
            }
            ("isinstance", [x, t]) => {
                let v = self.expr(x)?;
                let names = match t.call() {
                    Ok(("tuple", all)) => all,
                    _ => std::slice::from_ref(*t),
                };
                let r = self.is_type(&v, names, false);
                Ok(Value::new(T::Bool, &[r]))
            }
            ("format", [x, spec]) => {
                let v = self.expr(x)?;
                let Form::Text(s) = &spec.form else {
                    return self.plain(spec, "the format must be a literal");
                };
                let parts = self.spec_of(s, &[], spec)?;
                self.format(&v, &parts, span)
            }
            ("format", [x]) => {
                let v = self.expr(x)?;
                self.text(&v, span)
            }
            ("next", [x, rest @ ..]) => {
                let c = self.cell_at(n, "");
                let t = self.of(c);
                let out = self.fresh(t);
                let end = self.b.label();
                if !matches!(x.call(), Ok(("gen" | "call", _))) {
                    return self.plain(n, "next takes a generator expression");
                }
                self.each(x, &mut |p, v| {
                    p.merge(c, v.t, "a value", span)?;
                    let v = p.coerce(v, p.of(c), span);
                    p.hold(&out, &v);
                    p.b.jump(end);
                    Ok(())
                })?;
                if let [other] = rest {
                    let v = self.expr(other)?;
                    self.merge(c, v.t, "the default", other.span)?;
                    let v = self.coerce(&v, self.of(c), other.span);
                    self.hold(&out, &v);
                } else {
                    let none = self.literal("");
                    self.throw("StopIteration", &none, "R_END", span);
                }
                self.b.mark(end);
                Ok(Value {
                    t,
                    p: out.into_iter().map(Src::R).collect(),
                })
            }
            ("functools.reduce", [g, x, rest @ ..]) => {
                let c = self.cell_at(n, "");
                let list = self.collect(x)?;
                let mut it = self.over(&list, span)?;
                let (head, stop, none) = (self.b.label(), self.b.label(), self.b.label());
                let first = match rest {
                    [v] => self.expr(v)?,
                    _ => {
                        let v = self.step(&mut it, none, span)?;
                        self.b.jump(head);
                        self.b.mark(none);
                        let text = self.literal("");
                        self.throw("TypeError", &text, "R_EMPTY", span);
                        v
                    }
                };
                // The first value settles in front of the loop.
                let t = self.of(c);
                self.merge(c, first.t, "the value", span)?;
                let out = self.fresh(t);
                self.b.mark(head);
                let first = self.coerce(&first, t, span);
                self.hold(&out, &first);
                let again = self.b.label();
                self.b.mark(again);
                let now = Value {
                    t,
                    p: out.iter().map(|r| Src::R(*r)).collect(),
                };
                let v = self.step(&mut it, stop, span)?;
                let v = self.apply(g, &[now.clone(), v])?;
                self.merge(c, v.t, "the value", span)?;
                let v = self.coerce(&v, t, span);
                self.hold(&out, &v);
                self.b.jump(again);
                self.b.mark(stop);
                Ok(now)
            }
            ("exit" | "quit" | "sys.exit", _) => {
                self.exit(args, span)?;
                Ok(Value::new(T::Any, &[Src::K(0)]))
            }
            ("sys.setrecursionlimit", [x]) => {
                self.expr(x)?;
                Ok(Value::none())
            }
            ("math.gcd" | "math.lcm", _) => {
                let mut r = Self::int((name == "math.lcm").into());
                for x in all {
                    let v = self.whole(x)?;
                    self.limit(Bin::Ne, I64, v.p[0], Src::K(1 << 63), "R_OVERFLOW", span);
                    let v = Value::new(T::Int, &[self.magnitude(v.p[0])]);
                    let d = self.lib("_gcd", &[r.clone(), v.clone()], span)?;
                    r = if name == "math.gcd" {
                        d
                    } else {
                        let k = self.b.bin(Bin::Max, I64, d.p[0], Src::K(1));
                        let part = self.b.bin(Bin::Div, I64, r.p[0], k);
                        let v = self.exactly(Bin::Mul, I64, part, v.p[0], span);
                        Value::new(T::Int, &[v])
                    };
                }
                Ok(r)
            }
            ("math.prod", [x]) => {
                let mut f = Fold::new(self, "prod", n);
                f.begin(self, Self::int(1), n)?;
                self.each(x, &mut |p, v| f.take(p, v, n))?;
                f.finish(self, None, n)
            }
            ("math.fsum", [x]) => {
                let c = self.cell_at(n, "exact");
                self.merge(c, T::Float, "a value", span)?;
                let all = self.empty(T::List(c), 0);
                self.each(x, &mut |p, v| p.append(&all, v, span))?;
                self.lib("_exact_sum", &[all], span)
            }
            ("math.log", [x, base]) => {
                let (x, b) = (self.float_at(x)?, self.float_at(base)?);
                let x = self.real("_log", &[x], span)?;
                let b = self.real("_log", &[b], base.span)?;
                self.check(Bin::Ne, F64, b.p[0], Src::K(0), "R_ZERO", span);
                let r = self.b.bin(Bin::Div, F64, x.p[0], b.p[0]);
                Ok(Value::new(T::Float, &[r]))
            }
            (_, [a, b]) if in_maths(MATHS2, name).is_some() => {
                let (a, b) = (self.float_at(a)?, self.float_at(b)?);
                self.real(in_maths(MATHS2, name).unwrap_or(""), &[a, b], span)
            }
            ("math.hypot", all) => {
                let c = self.cell_at(n, "parts");
                let list = self.empty(T::List(c), 0);
                for x in all {
                    let v = self.float_at(x)?;
                    self.append(&list, &v, x.span)?;
                }
                let r = self.lib("_norm", &[list], span)?;
                Ok(r)
            }
            ("math.dist", [a, b]) => {
                let a = self.collect(a)?;
                let b = self.collect(b)?;
                let (x, y) = (self.length(&a), self.length(&b));
                self.check(Bin::Eq, U64, x, y, "R_VALUE", span);
                self.lib("_dist", &[a, b], span)
            }
            ("zlib.crc32" | "zlib.adler32" | "binascii.crc32", [x, start @ ..])
                if start.len() < 2 =>
            {
                let v = self.load_at(x)?;
                let v = self.view(&v, x.span)?;
                let v = self.keep(&v);
                let (f, first) = match name {
                    "zlib.adler32" => ("_adler32", 1),
                    _ => ("_crc32", 0),
                };
                let start = match start {
                    [s] => self.whole(s)?,
                    _ => Self::int(first),
                };
                self.lib(f, &[v, start], span)
            }
            ("math.ldexp", [x, k]) => {
                let x = self.float_at(x)?;
                let k = self.whole(k)?;
                let r = self.lib("_ldexp", &[x.clone(), k], span)?;
                self.still_finite(x.p[0], r.p[0], span);
                Ok(r)
            }
            ("math.comb" | "math.perm", [a, b]) => {
                let a = self.whole(a)?;
                let a = self.keep(&a);
                let b = self.whole(b)?;
                for v in [&a, &b] {
                    self.check(Bin::Ge, I64, v.p[0], Src::K(0), "R_VALUE", span);
                }
                let f = if name == "math.comb" {
                    "_comb"
                } else {
                    "_perm"
                };
                let r = self.lib(f, &[a, b], span)?;
                self.limit(Bin::Ge, I64, r.p[0], Src::K(0), "R_OVERFLOW", span);
                Ok(r)
            }
            ("math.perm", [_]) => self.call_builtin("math.factorial", f, args, n),
            ("math.isclose", [a, b]) => {
                let mut v = vec![self.float_at(a)?, self.float_at(b)?];
                for (name, or) in [("rel_tol", 1e-9f64), ("abs_tol", 0.0)] {
                    v.push(match take(&named, name) {
                        Some(x) => self.float_at(x)?,
                        None => Value::new(T::Float, &[Src::K(or.to_bits())]),
                    });
                }
                for x in &v[2..] {
                    self.check(Bin::Ge, F64, x.p[0], Src::K(0), "R_VALUE", span);
                }
                self.lib("_isclose", &v, span)
            }
            ("heapq.heapify", [x]) => {
                let h = self.load_at(x)?;
                self.lib("_heapify", &[h], span)?;
                Ok(Value::none())
            }
            ("heapq.heappush", [h, x]) => {
                let h = self.load_at(h)?;
                let v = self.expr(x)?;
                self.append(&h, &v, x.span)?;
                let n = self.length(&h);
                let last = self.b.bin(Bin::Sub, U64, n, Src::K(1));
                self.lib("_heap_up", &[h, Value::new(T::Int, &[last])], span)?;
                Ok(Value::none())
            }
            ("heapq.heappop", [h]) => {
                let h = self.load_at(h)?;
                let n = self.length(&h);
                self.check(Bin::Ne, U64, n, Src::K(0), "R_EMPTY", span);
                let top = self.element(&h, Src::K(0));
                self.lib("_heap_pop", &[h], span)?;
                Ok(top)
            }
            ("heapq.heappushpop" | "heapq.heapreplace", [h, x]) => {
                let h = self.load_at(h)?;
                let v = self.expr(x)?;
                let T::List(c) = h.t else { return Ok(v) };
                self.merge(c, v.t, "an element", x.span)?;
                let t = self.of(c);
                let v = self.coerce(&v, t, x.span);
                let out = self.fresh(t);
                self.hold(&out, &v);
                let (end, len) = (self.b.label(), self.length(&h));
                if name.ends_with("replace") {
                    self.check(Bin::Ne, U64, len, Src::K(0), "R_EMPTY", span);
                } else {
                    self.b.branch(Bin::Eq, U64, len, Src::K(0), true, end);
                }
                let top = self.element(&h, Src::K(0));
                if name.ends_with("pop") {
                    let less = self.compare("<", &top, &v, span)?;
                    self.b.branch(less.0, less.1, less.2, less.3, false, end);
                }
                self.set_element(&h, Src::K(0), &v, span)?;
                self.lib("_heap_down", &[h, Self::int(0)], span)?;
                self.hold(&out, &top);
                self.b.mark(end);
                Ok(Value {
                    t,
                    p: out.into_iter().map(Src::R).collect(),
                })
            }
            ("bisect.bisect_left" | "bisect.bisect_right" | "bisect.bisect", [xs, x]) => {
                let xs = self.load_at(xs)?;
                let v = self.expr(x)?;
                self.lib("_bisect", &[xs, v, flag(!name.ends_with("left"))], span)
            }
            ("bisect.insort", [xs, x]) => {
                let xs = self.load_at(xs)?;
                let v = self.expr(x)?;
                let T::List(c) = xs.t else {
                    return Ok(Value::none());
                };
                self.merge(c, v.t, "an element", x.span)?;
                let v = self.coerce(&v, self.of(c), x.span);
                let i = self.lib("_bisect", &[xs.clone(), v.clone(), flag(true)], span)?;
                self.lib("_insert", &[xs, i, v], span)?;
                Ok(Value::none())
            }
            _ => {
                if let Some((stream, method)) = name.rsplit_once('.')
                    && stream.starts_with("sys.std")
                {
                    if stream.starts_with("sys.stdin") {
                        let t = self.stream(f, &[]);
                        return self.read(t, method, args, n);
                    }
                    let fd = Src::K(if stream.starts_with("sys.stdout") {
                        1
                    } else {
                        2
                    });
                    return match (method, &all[..]) {
                        ("write", [x]) => {
                            let v = self.expr(x)?;
                            let v = self.solo(&v, mix::STR, "R_TYPE", x.span);
                            let v = match self.is_array(&v) {
                                true => self.view(&v, x.span)?,
                                false => v,
                            };
                            if !matches!(v.t, T::Str | T::Bytes | T::Any) {
                                return self.wrong(x.span, "str", v.t);
                            }
                            if let [p, len] = v.p[..] {
                                self.b.host(Host::PutS, &[fd, p, len, Src::K(0)], []);
                                return Ok(Value::new(T::Int, &[len]));
                            }
                            Ok(Self::int(0))
                        }
                        ("writelines", [x]) => {
                            let empty = self.literal("");
                            let list = self.collect(x)?;
                            let v = self.join_text(&empty, &list, x)?;
                            self.b
                                .host(Host::PutS, &[fd, v.p[0], v.p[1], Src::K(0)], []);
                            Ok(Value::none())
                        }
                        ("flush", []) => Ok(Value::none()),
                        _ => self.plain(f, "this stream has write and flush"),
                    };
                }
                let [x] = all[..] else {
                    let text = match self.known_name(name) {
                        true => format!("{name} does not take these arguments"),
                        false => format!("{name} is not supported"),
                    };
                    return Err(span.err("E_PLAIN", text));
                };
                let v = self.expr(x)?;
                self.convert(name, &v, n)
            }
        }
    }
    fn float_at(&mut self, n: &'a Node<'a>) -> Result<Value> {
        let v = self.load_at(n)?;
        let v = self.solo(&v, mix::NUMBER, "R_TYPE", n.span);
        if !matches!(v.t, T::Any | T::Float) && !self.numeric(v.t) {
            return self.wrong(n.span, "a number", v.t);
        }
        let v = self.coerce(&v, T::Float, n.span);
        Ok(self.keep(&v))
    }
    /// A function of math. An answer that is no number stands for a wrong
    /// argument, and an infinite one for a result that is too large.
    pub fn real(&mut self, f: &'a str, args: &[Value], at: Span) -> Result<Value> {
        let args: Vec<_> = args.iter().map(|v| self.coerce(v, T::Float, at)).collect();
        let r = self.lib(f, &args, at)?;
        if !matches!(r.t, T::Float | T::Any) {
            return self.wrong(at, "a float from the library", r.t);
        }
        let all = args
            .iter()
            .fold(Src::K(0), |a, v| self.b.bin(Bin::Add, F64, a, v.p[0]));
        if !matches!(f, "_degrees" | "_radians" | "_copysign" | "_ulp" | "_atan2") {
            let bad = self.b.bin(Bin::Ne, F64, r.p[0], r.p[0]);
            let fine = self.b.bin(Bin::Eq, F64, all, all);
            let bad = self.b.bin(Bin::And, Ty::Bool, bad, fine);
            self.check(Bin::Eq, Ty::Bool, bad, Src::K(0), "R_VALUE", at);
            self.still_finite(all, r.p[0], at);
        }
        Ok(r)
    }
    /// What a default factory makes. Only empty and zero values are possible.
    fn made_by(&mut self, n: &'a Node<'a>) -> Result<T> {
        if let Ok(("lambda", [_, body])) = n.call() {
            let empty = match body.call() {
                Ok(("list" | "dict" | "set", [])) => true,
                Ok(("tuple", items)) => items.iter().all(|n| n.is("0") || n.is("0.0")),
                Ok(("call", [f, rest @ ..])) => {
                    rest.is_empty() || self.path(f).is_some_and(|s| s.ends_with("defaultdict"))
                }
                Ok(_) => false,
                Err(_) => {
                    let text = matches!(&body.form, Form::Text(s) if s.is_empty());
                    text || ["0", "0.0", "False", "None"].iter().any(|s| body.is(s))
                }
            };
            if !empty {
                return self.plain(
                    body,
                    "a default other than zero or empty needs d.get(key, value)",
                );
            }
            return Ok(self.expr(body)?.t);
        }
        let t = self.annotation(n);
        if t == T::Any {
            return self.plain(n, "the default must be int, float, str, list, set or dict");
        }
        Ok(t)
    }
    /// Add the entries of a dict or of pairs.
    fn merge_into(&mut self, d: &Value, x: &'a Node<'a>, at: Span) -> Result<()> {
        self.source(x, &mut |p, v| p.copy_into(d, v, at), &mut |p, v| {
            let [k, v] = p.two(v, at)?;
            p.set_item(d, &k, &v, at)
        })
    }
    /// Use a dict as a whole, and anything else by its elements.
    fn source(
        &mut self,
        x: &'a Node<'a>,
        whole: &mut dyn FnMut(&mut Self, &Value) -> Result<()>,
        each: &mut dyn FnMut(&mut Self, &Value) -> Result<()>,
    ) -> Result<()> {
        let lazy = match x.call() {
            Ok(("gen", _)) => true,
            Ok(("call", [f, ..])) => match f.call() {
                Ok((".", [_, name])) => {
                    self.path(f).is_some() || ["items", "keys", "values"].iter().any(|s| name.is(s))
                }
                _ => self.path(f).is_some_and(|s| {
                    s != "dict" && (!s.contains('.') || s.starts_with("itertools."))
                }),
            },
            _ => false,
        };
        if lazy {
            return self.each(x, each);
        }
        let v = self.load_at(x)?;
        if let T::Dict(..) = v.t {
            return whole(self, &v);
        }
        let mut it = self.over(&v, x.span)?;
        let (head, stop) = (self.b.label(), self.b.label());
        self.b.mark(head);
        let v = self.step(&mut it, stop, x.span)?;
        each(self, &v)?;
        self.b.jump(head);
        self.b.mark(stop);
        Ok(())
    }
    fn copy_into(&mut self, d: &Value, v: &Value, at: Span) -> Result<()> {
        let (T::Dict(k, c, _), T::Dict(k2, c2, _)) = (d.t, v.t) else {
            return Ok(());
        };
        self.merge(k, self.of(k2), "a key", at)?;
        self.merge(c, self.of(c2), "a value", at)?;
        self.lib("_merge_dict", &[d.clone(), v.clone()], at)?;
        Ok(())
    }
    /// The two values of a pair.
    fn two(&mut self, v: &Value, at: Span) -> Result<[Value; 2]> {
        if v.t == T::Any {
            return Ok([v.clone(), v.clone()]);
        }
        let types = self.elements(v.t);
        if let [a, b] = types[..] {
            let n = self.parts(a).len();
            return Ok([
                Value::new(a, &cut(v, 0, n)),
                Value::new(b, &cut(v, n, self.parts(b).len())),
            ]);
        }
        let list = self.list_of(v, at)?;
        let n = self.length(&list);
        self.check(Bin::Eq, U64, n, Src::K(2), "R_VALUE", at);
        Ok([0, 1].map(|i| self.element(&list, Src::K(i))))
    }
    fn count_into(&mut self, d: &Value, x: &'a Node<'a>, n: &'a Node<'a>) -> Result<()> {
        let T::Dict(k, ..) = d.t else { return Ok(()) };
        let add = |p: &mut Self, v: &Value, by: &Value| {
            p.merge(k, v.t, "a key", x.span)?;
            let key = p.coerce(v, p.of(k), x.span);
            let e = p.lib("_slot", &[d.clone(), key], n.span)?.p[0];
            let values = p.column(d, 1);
            let old = p.element(&values, e);
            let new = p.arith("+", &old, by, n.span, n)?;
            p.set_element(&values, e, &new, n.span)
        };
        self.source(
            x,
            &mut |p, counts| {
                let mut it = p.entries(counts, 2, x.span)?;
                let (head, stop) = (p.b.label(), p.b.label());
                p.b.mark(head);
                let pair = p.step(&mut it, stop, x.span)?;
                let [key, by] = p.two(&pair, x.span)?;
                add(p, &key, &by)?;
                p.b.jump(head);
                p.b.mark(stop);
                Ok(())
            },
            &mut |p, v| add(p, v, &Self::int(1)),
        )
    }
    fn place_in(&mut self, list: &Value, v: &Value, n: &'a Node<'a>) -> Result<Value> {
        let list = self.list_of(list, n.span)?;
        let r = self.lib("_index_of", &[list, v.clone(), Self::int(0)], n.span)?;
        self.check(Bin::Ge, I64, r.p[0], Src::K(0), "R_VALUE", n.span);
        Ok(Value::new(T::Int, &r.p))
    }

    // Input.
    /// Load the input, and tell whether its lines are str or bytes.
    pub fn stream(&mut self, f: &'a Node<'a>, args: &'a [Node<'a>]) -> T {
        self.ready(f);
        let path = self.path(f).unwrap_or_default();
        let mode = args
            .get(1)
            .or(args.iter().find(|a| matches!(a.call(), Ok(("named", _)))));
        let mode = mode.map(|a| a.call().map_or(a, |c| &c.1[1]));
        let raw = mode.is_some_and(|a| matches!(&a.form, Form::Text(s) if s.contains('b')));
        let raw = raw || path.contains(".buffer");
        let load = if raw { "_load" } else { "_load_text" };
        let _ = self.lib(load, &[], f.span);
        if raw { T::Bytes } else { T::Str }
    }
    fn read(&mut self, t: T, name: &str, args: &'a [Node<'a>], n: &'a Node<'a>) -> Result<Value> {
        let like = Value::new(t, &[Src::K(0); 2]);
        match name {
            "read" => {
                let most = match args {
                    [x] => self.whole(x)?,
                    _ => Self::int(-1),
                };
                if like.t == T::Bytes {
                    let least = Src::K(u64::MAX);
                    self.check(Bin::Ge, I64, most.p[0], least, "R_VALUE", n.span);
                }
                self.lib("_rest", &[like, most], n.span)
            }
            "readline" => self.lib("_next_line", &[like], n.span),
            "readlines" => {
                let all = self.lib("_rest", &[like, Self::int(-1)], n.span)?;
                self.lib("_split_lines", &[all, flag(true)], n.span)
            }
            "close" => Ok(Value::none()),
            _ => self.plain(
                n,
                "input has read, readline, readlines and lines in a for loop",
            ),
        }
    }
    pub fn exit(&mut self, args: &'a [Node<'a>], at: Span) -> Result<()> {
        let v = match args {
            [] => Self::int(0),
            [x, ..] => self.expr(x)?,
        };
        if self.handler().is_some() {
            // Handlers see an exit like any other exception.
            self.changed |= !self.leaves;
            self.leaves = true;
            let (code, text) = match v.t {
                T::None | T::Any => (Src::K(0), self.literal("")),
                T::Int | T::Bool | T::Nat | T::Wide => (v.p[0], self.literal("")),
                _ => (Src::K(1), self.text(&v, at)?),
            };
            self.set_static(at::STATUS, code);
            self.throw("SystemExit", &text, "R_RAISE", at);
            return Ok(());
        }
        let code = match v.t {
            T::None | T::Any => Src::K(0),
            T::Int | T::Bool | T::Nat | T::Wide => self.b.convert(I64, I32, v.p[0]),
            _ => {
                let s = self.text(&v, at)?;
                self.b
                    .host(Host::PutS, &[Src::K(2), s.p[0], s.p[1], Src::K(1)], []);
                Src::K(1)
            }
        };
        self.b.ops.push(Op::Exit { v: code });
        Ok(())
    }
    /// A constant or list of a module.
    pub fn member(&mut self, m: &'a Node<'a>, name: &'a str, n: &'a Node<'a>) -> Result<Value> {
        self.ready(m);
        let Some(m) = self.path(m) else {
            return self.plain(n, "objects have only methods, call them with ()");
        };
        let float = |v: f64| Ok(Value::new(T::Float, &[Src::K(v.to_bits())]));
        match (m.as_str(), name) {
            ("math", "inf") => float(f64::INFINITY),
            ("math", "tau") => float(std::f64::consts::TAU),
            ("math", "pi") => float(std::f64::consts::PI),
            ("math", "e") => float(std::f64::consts::E),
            ("math", "nan") => float(f64::NAN),
            ("sys", "maxsize") => Ok(Self::int(i64::MAX)),
            ("sys", "argv") => {
                let c = self.cell_at(n, "");
                let list = self.empty(T::List(c), 0);
                let first = self.literal("program");
                self.append(&list, &first, n.span)?;
                let [count] = self.b.host(Host::ArgCount, &[], [U64]);
                let i = self.b.reg(U64);
                let (head, stop) = (self.b.label(), self.b.label());
                self.b.set(i, Src::K(0));
                self.b.mark(head);
                self.b.branch(Bin::Lt, U64, Src::R(i), count, false, stop);
                let [p, len] = self.b.host(Host::Arg, &[Src::R(i)], [U64; 2]);
                self.append(&list, &Value::new(T::Str, &[p, len]), n.span)?;
                let next = self.b.bin(Bin::Add, U64, Src::R(i), Src::K(1));
                self.b.set(i, next);
                self.b.jump(head);
                self.b.mark(stop);
                Ok(list)
            }
            ("string", "ascii_lowercase") => Ok(self.literal("abcdefghijklmnopqrstuvwxyz")),
            ("string", "ascii_uppercase") => Ok(self.literal("ABCDEFGHIJKLMNOPQRSTUVWXYZ")),
            ("string", "ascii_letters") => {
                Ok(self.literal("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"))
            }
            ("string", "digits") => Ok(self.literal("0123456789")),
            _ => self.plain(n, "this name of the module is not supported"),
        }
    }

    // Methods.
    fn get(
        &mut self,
        d: &Value,
        key: &Value,
        other: Option<&'a Node<'a>>,
        n: &'a Node<'a>,
    ) -> Result<Value> {
        let T::Dict(_, values, _) = d.t else {
            return Ok(Value::new(T::Any, &[Src::K(0)]));
        };
        let c = self.cell_at(n, "got");
        self.merge(c, self.of(values), "a value", n.span)?;
        let other = match other {
            Some(x) => self.expr(x)?,
            None => Value::none(),
        };
        self.merge(c, other.t, "the default", n.span)?;
        let t = self.of(c);
        let out = self.fresh(t);
        let other = self.coerce(&other, t, n.span);
        self.hold(&out, &other);
        let end = self.b.label();
        let e = self.seek(d, key, n.span)?;
        self.b.branch(Bin::Lt, I64, e, Src::K(0), true, end);
        let list = self.column(d, 1);
        let v = self.element(&list, e);
        let v = self.coerce(&v, t, n.span);
        self.hold(&out, &v);
        self.b.mark(end);
        Ok(Value {
            t,
            p: out.into_iter().map(Src::R).collect(),
        })
    }
    fn join_text(&mut self, sep: &Value, list: &Value, x: &'a Node<'a>) -> Result<Value> {
        let T::List(c) = list.t else {
            return Ok(self.zero(sep.t));
        };
        match self.of(c) {
            T::Any => {
                // Nothing was ever added.
                return Ok(self.zero(sep.t));
            }
            t if t == sep.t => {}
            t if self.kin(t, sep.t) && !matches!(t, T::Mix(m) if m & self.mask(sep.t) == 0) => {
                let c = self.cell_at(x, "texts");
                let all = self.empty(T::List(c), 0);
                let mut it = self.over(list, x.span)?;
                let (head, stop) = (self.b.label(), self.b.label());
                self.b.mark(head);
                let v = self.step(&mut it, stop, x.span)?;
                let v = self.unwrap(&v, x.span);
                let v = self.solo(&v, self.mask(sep.t), "R_TYPE", x.span);
                self.append(&all, &v, x.span)?;
                self.b.jump(head);
                self.b.mark(stop);
                return self.lib("_join", &[sep.clone(), all], x.span);
            }
            t => {
                let text = format!("join needs str, found {}, use map(str, ...)", self.show(t));
                return Err(x.span.err("E_TYPE", text));
            }
        }
        self.lib("_join", &[sep.clone(), list.clone()], x.span)
    }
    fn method(
        &mut self,
        v: &Value,
        name: &str,
        args: &'a [Node<'a>],
        n: &'a Node<'a>,
    ) -> Result<Value> {
        let v = self.unwrap(v, n.span);
        if let T::Mix(m) = v.t {
            let texts = mix::STR | mix::BYTES;
            let want = match name {
                "bit_length" | "bit_count" => mix::INT | mix::BOOL,
                "is_integer" => mix::INT | mix::BOOL | mix::FLOAT,
                _ => texts,
            };
            if m & want != 0 {
                let v = self.solo(&v, want, "R_ATTRIBUTE", n.span);
                return self.cases(&v, None, "R_ATTRIBUTE", n.span, &mut |p, v| {
                    p.method(v, name, args, n)
                });
            }
        }
        let (all, named) = split(args);
        let found = match v.t {
            T::Any => {
                for x in &all {
                    self.expr(x).ok();
                }
                return Ok(v);
            }
            T::Str | T::Bytes => self.text_method(&v, name, &all, &named, n)?,
            T::Found(_) if named.is_empty() => self.found_method(&v, name, &all, n)?,
            T::Fixed(_) if name == "copy" && all.is_empty() => {
                let all = self.peek(&v);
                let p = self.alloc(Src::K(8 * all.p.len() as u64));
                let list = Value::new(v.t, &[p]);
                self.fill(&list, 0, &all);
                Some(list)
            }
            T::List(c) => {
                let bytes = match self.array(c) {
                    true => self.array_method(&v, name, &all)?,
                    false => None,
                };
                match bytes {
                    Some(v) => self.text_method(&v, name, &all, &named, n)?,
                    None => self.list_method(&v, name, &all, &named, n)?,
                }
            }
            T::Row(_) if matches!(name, "index" | "count") => {
                let v = self.list_of(&v, n.span)?;
                self.list_method(&v, name, &all, &named, n)?
            }
            T::Tuple(_) if matches!(name, "index" | "count") => {
                let v = self.list_of(&v, n.span)?;
                self.list_method(&v, name, &all, &named, n)?
            }
            T::Dict(..) => self.dict_method(&v, name, &all, &named, n)?,
            T::Set(_) => self.set_method(&v, name, &all, n)?,
            T::Wide if name == "bit_length" => {
                let half = self.halves(&v);
                Some(self.lib("_wide_length", &half, n.span)?)
            }
            T::Int | T::Nat | T::Bool => match name {
                "bit_length" | "bit_count" => {
                    let x = if v.t == T::Nat {
                        v.p[0]
                    } else {
                        self.magnitude(v.p[0])
                    };
                    let op = if name == "bit_count" {
                        Un::Popcnt
                    } else {
                        Un::Clz
                    };
                    let d = self.b.reg(U64);
                    self.b.ops.push(Op::Un {
                        op,
                        ty: U64,
                        d,
                        a: x,
                    });
                    let r = match op {
                        Un::Clz => self.b.bin(Bin::Sub, U64, Src::K(64), Src::R(d)),
                        _ => Src::R(d),
                    };
                    Some(Value::new(T::Int, &[r]))
                }
                _ => None,
            },
            T::Float if name == "is_integer" => {
                let f = self.lib("_floor", std::slice::from_ref(&v), n.span)?;
                Some(self.bool((Bin::Eq, F64, f.p[0], v.p[0])))
            }
            _ => None,
        };
        found.ok_or_else(|| {
            let text = format!(
                "{} has no method '{name}' for these arguments",
                self.show(v.t)
            );
            n.span.err("E_PLAIN", text)
        })
    }
    /// A text argument.
    fn word_arg(&mut self, v: &Value, x: &'a Node<'a>) -> Result<Value> {
        let s = self.load_at(x)?;
        let s = self.solo(&s, self.mask(v.t), "R_TYPE", x.span);
        if s.t != v.t && s.t != T::Any {
            return self.wrong(x.span, &self.show(v.t), s.t);
        }
        Ok(s)
    }
    fn text_method(
        &mut self,
        v: &Value,
        name: &str,
        args: &[&'a Node<'a>],
        named: &[(&'a str, &'a Node<'a>)],
        n: &'a Node<'a>,
    ) -> Result<Option<Value>> {
        let at = n.span;
        let (yes, no) = (flag(true), flag(false));
        let s = v.clone();
        let r = match (name, args) {
            ("strip" | "lstrip" | "rstrip", _) => {
                let (l, r) = (flag(name != "rstrip"), flag(name != "lstrip"));
                match args {
                    [x] if !x.is("None") => {
                        let set = self.word_arg(v, x)?;
                        self.lib("_strip_set", &[s, set, l, r], at)?
                    }
                    _ => self.lib("_strip", &[s, l, r], at)?,
                }
            }
            ("split" | "rsplit", _) => {
                let most = args.get(1).copied().or_else(|| take(named, "maxsplit"));
                let most = match most {
                    Some(x) => self.whole(x)?,
                    None => Self::int(-1),
                };
                let sep = args.first().copied().or_else(|| take(named, "sep"));
                match sep {
                    Some(x) if !x.is("None") => {
                        let sep = self.word_arg(v, x)?;
                        if sep.t == T::Any {
                            return Ok(Some(sep));
                        }
                        self.check(Bin::Ne, U64, sep.p[1], Src::K(0), "R_VALUE", at);
                        let f = if name == "split" {
                            "_split_on"
                        } else {
                            "_split_last"
                        };
                        self.lib(f, &[s, sep, most], at)?
                    }
                    _ if name == "rsplit" && most.p[0] != Src::K(u64::MAX) => {
                        return self.plain(n, "rsplit with a limit needs a separator");
                    }
                    _ => self.lib("_split", &[s, most], at)?,
                }
            }
            ("splitlines", _) => self.lib("_split_lines", &[s, no], at)?,
            ("join", [x]) => {
                let list = match x.call() {
                    Ok(("call" | "gen" | "listcomp", _)) => self.collect(x)?,
                    _ => {
                        let v = self.glance(x)?;
                        self.list_of(&v, x.span)?
                    }
                };
                self.join_text(v, &list, x)?
            }
            ("replace", [a, b, rest @ ..]) => {
                let a = self.word_arg(v, a)?;
                let b = self.word_arg(v, b)?;
                let most = match rest {
                    [x] => self.whole(x)?,
                    _ => Self::int(-1),
                };
                self.lib("_replace", &[s, a, b, most], at)?
            }
            ("find" | "index" | "rfind" | "rindex", [x, rest @ ..]) => {
                let x = self.word_arg(v, x)?;
                let (from, to) = self.window(v, rest)?;
                let f = if name.starts_with('r') {
                    "_find_last"
                } else {
                    "_find"
                };
                let r = self.lib(f, &[s, x, from, to], at)?;
                if name.ends_with("index") {
                    self.check(Bin::Ge, I64, r.p[0], Src::K(0), "R_VALUE", at);
                }
                r
            }
            ("count", [x, rest @ ..]) => {
                let x = self.word_arg(v, x)?;
                let s = self.part_text(v, rest)?;
                self.lib("_count", &[s, x], at)?
            }
            ("startswith" | "endswith", [x, rest @ ..]) => {
                let f = if name == "startswith" {
                    "_starts"
                } else {
                    "_ends"
                };
                let s = self.part_text(v, rest)?;
                if let Ok(("tuple", items)) = x.call() {
                    let d = self.b.reg(Ty::Bool);
                    let end = self.b.label();
                    self.b.set(d, Src::K(1));
                    for x in items {
                        let x = self.word_arg(v, x)?;
                        let r = self.lib(f, &[s.clone(), x], at)?;
                        self.b
                            .branch(Bin::Ne, Ty::Bool, r.p[0], Src::K(0), true, end);
                    }
                    self.b.set(d, Src::K(0));
                    self.b.mark(end);
                    return Ok(Some(Value::new(T::Bool, &[Src::R(d)])));
                }
                let x = self.word_arg(v, x)?;
                self.lib(f, &[s, x], at)?
            }
            ("removeprefix" | "removesuffix", [x]) => {
                let x = self.word_arg(v, x)?;
                self.lib("_without", &[s, x, flag(name == "removesuffix")], at)?
            }
            ("partition" | "rpartition", [x]) => {
                let x = self.word_arg(v, x)?;
                if x.t != T::Any {
                    self.check(Bin::Ne, U64, x.p[1], Src::K(0), "R_VALUE", at);
                }
                self.lib("_partition", &[s, x, flag(name == "rpartition")], at)?
            }
            ("lower" | "casefold", []) => self.lib("_case", &[s, Self::int(0)], at)?,
            ("upper", []) => self.lib("_case", &[s, Self::int(1)], at)?,
            ("swapcase", []) => self.lib("_case", &[s, Self::int(2)], at)?,
            ("title", []) => self.lib("_case", &[s, Self::int(3)], at)?,
            ("capitalize", []) => self.lib("_case", &[s, Self::int(4)], at)?,
            ("isdigit" | "isdecimal" | "isnumeric", []) => {
                self.lib("_consists", &[s, Self::int(0)], at)?
            }
            ("isalpha", []) => self.lib("_consists", &[s, Self::int(1)], at)?,
            ("isalnum", []) => self.lib("_consists", &[s, Self::int(2)], at)?,
            ("isspace", []) => self.lib("_consists", &[s, Self::int(3)], at)?,
            ("isupper", []) => self.lib("_cased", &[s, yes], at)?,
            ("islower", []) => self.lib("_cased", &[s, no], at)?,
            ("zfill", [x]) => {
                let w = self.whole(x)?;
                let zero = self.like(v, "0");
                self.lib("_pad", &[s, w, zero, Self::int(61)], at)?
            }
            ("ljust" | "rjust" | "center", [x, rest @ ..]) => {
                let w = self.whole(x)?;
                let fill = match rest {
                    [x] => self.word_arg(v, x)?,
                    _ => self.like(v, " "),
                };
                if fill.t == T::Any {
                    return Ok(Some(fill));
                }
                self.check(Bin::Eq, U64, fill.p[1], Src::K(1), "R_VALUE", at);
                match name {
                    "center" => self.lib("_center", &[s, w, fill], at)?,
                    "ljust" => self.lib("_pad", &[s, w, fill, Self::int(60)], at)?,
                    _ => self.lib("_pad", &[s, w, fill, Self::int(62)], at)?,
                }
            }
            ("hex", []) if v.t == T::Bytes => self.lib("_hex", &[s], at)?,
            ("encode" | "decode", _) if (v.t == T::Str) == (name == "encode") => {
                let code = args.first().copied().or_else(|| take(named, "encoding"));
                let code = match code.map(|n| &n.form) {
                    None => "utf8".to_owned(),
                    Some(Form::Text(s)) => s.to_lowercase().replace(['-', '_'], ""),
                    _ => return self.plain(n, "the encoding must be a literal"),
                };
                match code.as_str() {
                    "utf8" => {}
                    "ascii" | "latin1" | "iso88591" => {
                        let fine = self.lib("_ascii", &[s], at)?;
                        self.check(Bin::Ne, Ty::Bool, fine.p[0], Src::K(0), "R_VALUE", at);
                    }
                    _ => return self.plain(n, "the encodings are utf-8 and ascii"),
                }
                Value::new(if name == "encode" { T::Bytes } else { T::Str }, &v.p)
            }
            ("isascii", []) => self.lib("_ascii", &[s], at)?,
            _ => return Ok(None),
        };
        Ok(Some(r))
    }
    fn like(&mut self, v: &Value, s: &str) -> Value {
        let s = self.literal(s);
        Value { t: v.t, p: s.p }
    }
    /// The start and end of a search.
    fn window(&mut self, v: &Value, args: &[&'a Node<'a>]) -> Result<(Value, Value)> {
        let (len, zero) = (v.p[1], Src::K(0));
        let from = match args.first() {
            Some(x) if !x.is("None") => {
                let raw = self.whole(x)?;
                let past = self.b.bin(Bin::Add, I64, len, Src::K(1));
                // Nothing starts behind the end, not even an empty text.
                let most = self.b.bin(Bin::Min, I64, raw.p[0], past);
                let d = self.b.reg(I64);
                let end = self.b.label();
                self.b.set(d, most);
                self.b.branch(Bin::Ge, I64, most, zero, true, end);
                let back = self.b.bin(Bin::Add, I64, most, len);
                let back = self.b.bin(Bin::Max, I64, back, zero);
                self.b.set(d, back);
                self.b.mark(end);
                Src::R(d)
            }
            _ => zero,
        };
        let to = match args.get(1) {
            Some(x) => self.bound(x, len, len)?,
            None => len,
        };
        let [from, to] = [from, to].map(|p| Value::new(T::Int, &[p]));
        Ok((from, to))
    }
    fn part_text(&mut self, v: &Value, args: &[&'a Node<'a>]) -> Result<Value> {
        if args.is_empty() {
            return Ok(v.clone());
        }
        let (from, to) = self.window(v, args)?;
        // A negative length is less than an empty text, which is then absent.
        let p = self.b.bin(Bin::Add, U64, v.p[0], from.p[0]);
        let len = self.b.bin(Bin::Sub, U64, to.p[0], from.p[0]);
        Ok(Value::new(v.t, &[p, len]))
    }
    fn list_method(
        &mut self,
        v: &Value,
        name: &str,
        args: &[&'a Node<'a>],
        named: &[(&'a str, &'a Node<'a>)],
        n: &'a Node<'a>,
    ) -> Result<Option<Value>> {
        let at = n.span;
        let T::List(c) = v.t else { return Ok(None) };
        let list = v.clone();
        match (name, args) {
            ("append", [x]) => {
                let v = self.expr(x)?;
                self.append(&list, &v, x.span)?;
            }
            ("extend", [x]) => {
                if let Ok(("gen", _)) = x.call() {
                    self.each(x, &mut |p, v| p.append(&list, v, x.span))?;
                } else {
                    let v = match x.call() {
                        Ok(("call", _)) if !self.array(c) => self.collect(x)?,
                        _ => self.load_at(x)?,
                    };
                    self.extend(&list, &v, at)?;
                }
            }
            ("appendleft", [x]) | ("insert", [_, x]) => {
                let i = match args {
                    [i, _] => self.whole(i)?,
                    _ => Self::int(0),
                };
                let v = self.expr(x)?;
                let v = self.settle(c, &v, x.span)?;
                let f = if i.p[0] == Src::K(0) {
                    "_push_front"
                } else {
                    "_insert"
                };
                let args = [list, i, v];
                self.lib(f, &args, at)?;
            }
            ("extendleft", [x]) => {
                self.each(x, &mut |p, v| {
                    let v = p.settle(c, v, x.span)?;
                    p.lib("_push_front", &[list.clone(), Self::int(0), v], at)?;
                    Ok(())
                })?;
            }
            ("pop" | "popleft", _) => {
                let len = self.length(v);
                self.check(Bin::Ne, U64, len, Src::K(0), "R_EMPTY", at);
                let last = self.b.bin(Bin::Sub, U64, len, Src::K(1));
                let i = match args {
                    _ if name == "popleft" => Src::K(0),
                    [x] => {
                        let i = self.expr(x)?;
                        self.place_of(len, &i, at)?
                    }
                    _ => last,
                };
                let x = self.element(v, i);
                if i == last {
                    self.store_word(v.p[0], 1, last);
                } else {
                    self.lib("_drop", &[list, Value::new(T::Int, &[i])], at)?;
                }
                return Ok(Some(x));
            }
            ("remove", [x]) => {
                let x = self.expr(x)?;
                let i = self.place_in(v, &x, n)?;
                self.lib("_drop", &[list, i], at)?;
            }
            ("index", [x]) => {
                let x = self.expr(x)?;
                return self.place_in(v, &x, n).map(Some);
            }
            ("count", [x]) => {
                let x = self.expr(x)?;
                return self.lib("_count_of", &[list, x], at).map(Some);
            }
            ("sort", []) if !self.array(c) => {
                self.sort(&list, take(named, "key"), take(named, "reverse"), n)?;
            }
            ("reverse", []) => {
                self.lib("_reverse", &[list], at)?;
            }
            ("rotate", _) => {
                let k = match args {
                    [x] => self.whole(x)?,
                    _ => Self::int(1),
                };
                self.lib("_rotate", &[list, k], at)?;
            }
            ("copy", []) => {
                let len = self.length(v);
                return self.part_of(v, Src::K(0), len, at).map(Some);
            }
            ("clear", []) => self.store_word(v.p[0], 1, Src::K(0)),
            _ => return Ok(None),
        }
        Ok(Some(Value::none()))
    }
    fn dict_method(
        &mut self,
        v: &Value,
        name: &str,
        args: &[&'a Node<'a>],
        named: &[(&'a str, &'a Node<'a>)],
        n: &'a Node<'a>,
    ) -> Result<Option<Value>> {
        let at = n.span;
        let T::Dict(k, c, kind) = v.t else {
            return Ok(None);
        };
        let d = v.clone();
        match (name, args) {
            ("get", [x, rest @ ..]) => {
                let key = self.expr(x)?;
                let other = rest.first().copied().or_else(|| take(named, "default"));
                return self.get(v, &key, other, n).map(Some);
            }
            ("items" | "keys" | "values", []) => {
                let what = ["keys", "values", "items"]
                    .iter()
                    .position(|s| *s == name)
                    .unwrap();
                let list = self.cell_at(n, "all");
                let list = self.empty(T::List(list), 0);
                let mut it = self.entries(v, what as u64, at)?;
                let (head, stop) = (self.b.label(), self.b.label());
                self.b.mark(head);
                let x = self.step(&mut it, stop, at)?;
                self.append(&list, &x, at)?;
                self.b.jump(head);
                self.b.mark(stop);
                return Ok(Some(list));
            }
            ("setdefault", [x, rest @ ..]) => {
                let key = self.expr(x)?;
                let other = match rest {
                    [x] => self.expr(x)?,
                    _ => Value::none(),
                };
                self.merge(k, key.t, "a key", at)?;
                self.merge(c, other.t, "a value", at)?;
                let key = self.coerce(&key, self.of(k), at);
                let key = self.keep(&key);
                let (old, end) = (self.b.label(), self.b.label());
                let t = self.of(c);
                let out = self.fresh(t);
                let e = self.lib("_find_key", &[d.clone(), key.clone()], at)?.p[0];
                self.b.branch(Bin::Ge, I64, e, Src::K(0), true, old);
                let other = self.coerce(&other, t, at);
                self.hold(&out, &other);
                self.set_item(&d, &key, &other, at)?;
                self.b.jump(end);
                self.b.mark(old);
                let list = self.column(&d, 1);
                let x = self.element(&list, e);
                self.hold(&out, &x);
                self.b.mark(end);
                return Ok(Some(Value {
                    t,
                    p: out.into_iter().map(Src::R).collect(),
                }));
            }
            ("pop", [x, rest @ ..]) => {
                let key = self.expr(x)?;
                let got = self.cell_at(n, "got");
                self.merge(got, self.of(c), "a value", at)?;
                let other = match rest {
                    [x] => Some(self.expr(x)?),
                    _ => None,
                };
                if let Some(o) = &other {
                    self.merge(got, o.t, "the default", at)?;
                }
                let t = self.of(got);
                let out = self.fresh(t);
                let end = self.b.label();
                let e = self.seek(&d, &key, at)?;
                if let Some(o) = other {
                    let o = self.coerce(&o, t, at);
                    self.hold(&out, &o);
                    self.b.branch(Bin::Lt, I64, e, Src::K(0), true, end);
                } else {
                    self.check(Bin::Ge, I64, e, Src::K(0), "R_KEY", at);
                }
                let list = self.column(&d, 1);
                let x = self.element(&list, e);
                let x = self.coerce(&x, t, at);
                self.hold(&out, &x);
                self.lib("_forget", &[d, Value::new(T::Int, &[e])], at)?;
                self.b.mark(end);
                return Ok(Some(Value {
                    t,
                    p: out.into_iter().map(Src::R).collect(),
                }));
            }
            ("popitem", []) => {
                let len = self.length(v);
                self.check(Bin::Ne, U64, len, Src::K(0), "R_KEY", at);
                let e = self.lib("_last_entry", std::slice::from_ref(&d), at)?;
                let (keys, values) = (self.column(v, 0), self.column(v, 1));
                let key = self.element(&keys, e.p[0]);
                let x = self.element(&values, e.p[0]);
                self.lib("_forget", &[d, e], at)?;
                return Ok(Some(self.pack(n, &[key, x])));
            }
            ("update" | "subtract", _) if kind == 2 => {
                if name == "subtract" {
                    return Ok(None);
                }
                for x in args {
                    self.count_into(v, x, n)?;
                }
            }
            ("update", _) => {
                for x in args {
                    self.merge_into(v, x, at)?;
                }
                for (name, x) in named {
                    let key = self.literal(name);
                    let x = self.expr(x)?;
                    self.set_item(v, &key, &x, at)?;
                }
            }
            ("copy", []) => {
                let r = self.empty(v.t, 0);
                self.copy_into(&r, v, at)?;
                return Ok(Some(r));
            }
            ("clear", []) => {
                self.lib("_clear", &[d], at)?;
            }
            ("most_common", _) => {
                let pairs = self.cell_at(n, "all");
                let pairs = self.empty(T::List(pairs), 0);
                let keys = self.empty(T::List(c), 0);
                let mut it = self.entries(v, 2, at)?;
                let (head, stop) = (self.b.label(), self.b.label());
                self.b.mark(head);
                let x = self.step(&mut it, stop, at)?;
                self.append(&pairs, &x, at)?;
                let [_, count] = self.two(&x, at)?;
                self.append(&keys, &count, at)?;
                self.b.jump(head);
                self.b.mark(stop);
                let order = self.lib("_order", &[keys, flag(true)], at)?;
                self.lib("_arrange", &[pairs.clone(), order], at)?;
                if let [x] = args {
                    let len = self.length(&pairs);
                    let most = self.whole(x)?.p[0];
                    let most = self.b.bin(Bin::Max, I64, most, Src::K(0));
                    let most = self.b.bin(Bin::Min, I64, most, len);
                    self.store_word(pairs.p[0], 1, most);
                }
                return Ok(Some(pairs));
            }
            _ => return Ok(None),
        }
        Ok(Some(Value::none()))
    }
    fn set_method(
        &mut self,
        v: &Value,
        name: &str,
        args: &[&'a Node<'a>],
        n: &'a Node<'a>,
    ) -> Result<Option<Value>> {
        let at = n.span;
        let T::Set(c) = v.t else { return Ok(None) };
        let set = v.clone();
        let op = match name {
            "union" => "|",
            "intersection" | "intersection_update" => "&",
            "difference" | "difference_update" => "-",
            "symmetric_difference" => "^",
            _ => "",
        };
        match (name, args) {
            ("add", [x]) => {
                let x = self.expr(x)?;
                self.add(v, &x, at)?;
            }
            ("discard" | "remove", [x]) => {
                let x = self.expr(x)?;
                let e = self.seek(&set, &x, at)?;
                let end = self.b.label();
                if name == "remove" {
                    self.check(Bin::Ge, I64, e, Src::K(0), "R_KEY", at);
                } else {
                    self.b.branch(Bin::Lt, I64, e, Src::K(0), true, end);
                }
                self.lib("_forget", &[set, Value::new(T::Int, &[e])], at)?;
                self.b.mark(end);
            }
            ("pop", []) => {
                let len = self.length(v);
                self.check(Bin::Ne, U64, len, Src::K(0), "R_KEY", at);
                let e = self.lib("_last_entry", std::slice::from_ref(&set), at)?;
                let keys = self.column(v, 0);
                let x = self.element(&keys, e.p[0]);
                self.lib("_forget", &[set, e], at)?;
                return Ok(Some(x));
            }
            ("update", _) => {
                for x in args {
                    self.each(x, &mut |p, x| p.add(v, x, at))?;
                }
            }
            ("copy", []) => {
                let r = self.empty(v.t, 0);
                self.lib("_merge_set", &[r.clone(), set], at)?;
                return Ok(Some(r));
            }
            ("clear", []) => {
                self.lib("_clear", &[set], at)?;
            }
            ("issubset" | "issuperset" | "isdisjoint", [x]) => {
                let x = self.as_set(x, c, n)?;
                let t = match name {
                    "issubset" => self.compare("<=", v, &x, at)?,
                    "issuperset" => self.compare("<=", &x, v, at)?,
                    _ => {
                        let both = self.arith("&", v, &x, at, n)?;
                        (Bin::Eq, U64, self.length(&both), Src::K(0))
                    }
                };
                return Ok(Some(self.bool(t)));
            }
            (_, [x]) if !op.is_empty() => {
                let x = self.as_set(x, c, n)?;
                let r = self.arith(op, v, &x, at, n)?;
                if name.ends_with("update") {
                    self.lib("_clear", std::slice::from_ref(&set), at)?;
                    self.lib("_merge_set", &[set, r], at)?;
                } else {
                    return Ok(Some(r));
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(Value::none()))
    }
    fn as_set(&mut self, x: &'a Node<'a>, c: Cell, n: &'a Node<'a>) -> Result<Value> {
        if !matches!(x.call(), Ok(("call" | "gen", _))) {
            let v = self.load_at(x)?;
            if let T::Set(k) = v.t {
                self.merge(c, self.of(k), "an element", x.span)?;
                return Ok(v);
            }
        }
        let set = self.empty(T::Set(c), 0);
        self.each(x, &mut |p, v| p.add(&set, v, n.span))?;
        Ok(set)
    }

    // What only the library uses.
    fn intrinsic(&mut self, name: &'a str, args: &'a [Node<'a>], n: &'a Node<'a>) -> Result<Value> {
        let at = n.span;
        let mut v = Vec::new();
        for x in args {
            let x = self.expr(x)?;
            v.push(x);
        }
        if self.library.contains_key(name) {
            return self.lib(name, &v, at);
        }
        let a = |i: usize| {
            v.get(i)
                .and_then(|v| v.p.first().copied())
                .unwrap_or(Src::K(0))
        };
        let known = |s: Src| match s {
            Src::K(k) => k,
            Src::R(_) => 0,
        };
        let int = |s: Src| Ok(Value::new(T::Int, &[s]));
        let text = |p: Src, len: Src| Ok(Value::new(T::Str, &[p, len]));
        match name {
            "_static" => int(self.get_static(known(a(0)))),
            "_setstatic" => {
                self.set_static(known(a(0)), a(1));
                Ok(Value::none())
            }
            "_place" => int(self.word(known(a(0)))),
            "_word" => int(self.load_word(U64, a(0), Src::K(0))),
            "_setword" => {
                self.store_word(a(0), 0, a(1));
                Ok(Value::none())
            }
            "_byte" => int(self.b.load(Ty::U(8), a(0), Src::K(0))),
            "_setbyte" => {
                self.b.store(Ty::U(8), a(0), Src::K(0), a(1));
                Ok(Value::none())
            }
            "_copy" => {
                self.b.host(Host::Copy, &[a(0), a(1), a(2)], []);
                Ok(Value::none())
            }
            "_float" => Ok(Value::new(T::Float, &[self.b.load(F64, a(0), Src::K(0))])),
            "_abs" => {
                let (d, a) = (self.b.reg(F64), a(0));
                let (op, ty) = (Un::Abs, F64);
                self.b.ops.push(Op::Un { op, ty, d, a });
                Ok(Value::new(T::Float, &[Src::R(d)]))
            }
            "_ptr" => int(a(0)),
            "_table" => int(self.b.text(&tables::table(known(a(0)))).base),
            "_text" => text(a(0), a(1)),
            "_like" => Ok(Value::new(v[0].t, &[a(1), a(2)])),
            "_at" => int(self.b.load(Ty::U(8), a(0), a(1))),
            "_scan" => {
                let [r] = self.b.host(Host::Find8, &[a(0), a(1), a(2)], [U64]);
                int(r)
            }
            "_same" => {
                let [r] = self
                    .b
                    .host(Host::Equal, &[a(0), a(2), a(1), a(2)], [Ty::Bool]);
                Ok(Value::new(T::Bool, &[r]))
            }
            "_small" => {
                let most = self.b.bin(Bin::Div, U64, Src::K(1 << 32), a(0));
                self.limit(Bin::Le, U64, a(1), most, "R_MEMORY", at);
                Ok(Value::none())
            }
            "_full" => {
                let trap = self.b.trap("R_MEMORY", 0);
                self.b.ops.push(Op::Trap { trap });
                let next = self.b.label();
                self.b.mark(next);
                Ok(Value::none())
            }
            "_reserve" => {
                self.reserve(&v[0], a(1))?;
                Ok(Value::none())
            }
            "_setlen" => {
                self.store_word(a(0), 1, a(1));
                Ok(Value::none())
            }
            "_wipe" => {
                let T::List(c) = v[0].t else { unreachable!() };
                let size = Src::K(self.stride(c));
                let data = self.load_word(U64, a(0), Src::K(0));
                let from = self.b.bin(Bin::Mul, U64, a(1), size);
                let count = self.b.bin(Bin::Sub, U64, a(2), a(1));
                let bytes = self.b.bin(Bin::Mul, U64, count, size);
                let p = self.b.bin(Bin::Add, U64, data, from);
                self.b.host(Host::Zero, &[p, bytes], []);
                Ok(Value::none())
            }
            "_new" => Ok(self.empty(v[0].t, 0)),
            "_head" => int(a(0)),
            "_size" => {
                let T::List(c) = v[0].t else { unreachable!() };
                let size = self.stride(c);
                int(Src::K(size))
            }
            "_alike" => Ok(flag(match (v[0].t, v[1].t) {
                (T::List(a), T::List(b)) => {
                    self.thin(a) == self.thin(b) && self.alike(self.of(a), self.of(b))
                }
                _ => false,
            })),
            "_raw" => int(a(0)),
            "_rank" => int(self.rank(&v[0], at)?),
            "_ranked" => {
                let T::List(c) = v[0].t else { unreachable!() };
                let t = self.of(c);
                Ok(flag(matches!(t, T::Bool | T::Int | T::Nat | T::Float)))
            }
            "_low_byte" => {
                let d = self.b.reg(U64);
                let (op, ty, a) = (Un::Ctz, U64, a(0));
                self.b.ops.push(Op::Un { op, ty, d, a });
                int(self.b.bin(Bin::Shr, U64, Src::R(d), Src::K(3)))
            }
            "_keys" => Ok(self.column(&v[0], 0)),
            "_vals" => Ok(self.column(&v[0], 1)),
            "_hashes" => Ok(self.column(&v[0], 2)),
            "_index" => Ok(self.column(&v[0], 3)),
            "_live" => int(self.length(&v[0])),
            "_setlive" => {
                self.store_word(a(0), 4, a(1));
                Ok(Value::none())
            }
            "_blank" => {
                if let T::Dict(_, c, kind) = v[0].t {
                    let t = self.of(c);
                    let blank = match (kind, t) {
                        (1, T::Opt(c)) => {
                            let v = self.blank(self.of(c));
                            self.coerce(&v, t, at)
                        }
                        (1, _) => self.blank(t),
                        (4, _) => self.coerce(&Value::new(T::Float, &[Src::K(0)]), t, at),
                        (5, _) => self.coerce(&Value::new(T::Str, &[Src::K(0); 2]), t, at),
                        (6, _) => self.coerce(&flag(false), t, at),
                        (7, _) => self.coerce(&Value::none(), t, at),
                        (8, _) => self.coerce(&Value::new(T::Bytes, &[Src::K(0); 2]), t, at),
                        _ => self.coerce(&Self::int(0), t, at),
                    };
                    let values = self.column(&v[0], 1);
                    self.append(&values, &blank, at)?;
                }
                Ok(Value::none())
            }
            "_move" => {
                let columns = if let T::Dict(..) = v[0].t { 2 } else { 1 };
                for i in 0..columns {
                    let list = self.column(&v[0], i);
                    let x = self.element(&list, a(1));
                    self.set_element(&list, a(2), &x, at)?;
                }
                Ok(Value::none())
            }
            "_cut" => {
                for i in 0..3 {
                    let list = self.column(&v[0], i);
                    self.store_word(list.p[0], 1, a(1));
                }
                Ok(Value::none())
            }
            "_seek" => int(self.seek(&v[0], &v[1], at)?),
            "_hash" => int(self.hash(&v[0], at)?),
            "_cmp" => int(self.order(&v[0], &v[1], at)?),
            "_bits" => Ok(Value::new(T::Nat, &[self.bits(U64, a(0))])),
            "_signed" => int(a(0)),
            "_trunc" => int(self.b.convert(F64, I64, a(0))),
            "_real" => Ok(Value::new(T::Float, &[self.bits(F64, a(0))])),
            "_inf" => Ok(Value::new(T::Float, &[Src::K(f64::INFINITY.to_bits())])),
            "_number" => {
                let args = [v[0].p[0], v[0].p[1]];
                let [code, x] = self.b.host(Host::Parse(F64), &args, [U64, F64]);
                let all = [Value::new(T::Int, &[code]), Value::new(T::Float, &[x])];
                Ok(self.pack(n, &all))
            }
            "_show" => {
                let p = self.alloc(Src::K(352));
                let [len] = self.b.host(Host::Show(F64), &[p, a(0)], [U64]);
                text(p, len)
            }
            "_buffer" => {
                if !self.reads {
                    self.reads = true;
                    self.changed = true;
                }
                int(self.word(4096))
            }
            "_read" => {
                let [n] = self.b.host(Host::Read, &[a(0), a(1)], [U64]);
                int(n)
            }
            "_append" => {
                self.append(&v[0], &v[1], at)?;
                Ok(Value::none())
            }
            "len" => int(self.length(&v[0])),
            "min" | "max" => {
                let op = if name == "min" { Bin::Min } else { Bin::Max };
                let r = v[1..]
                    .iter()
                    .fold(a(0), |x, y| self.b.bin(op, I64, x, y.p[0]));
                int(r)
            }
            "repr" => self.repr(&v[0], at),
            "float" => Ok(self.coerce(&v[0], T::Float, at)),
            _ => Err(at.err("E_NAME", format!("unknown function '{name}'"))),
        }
    }
    /// Whether values of two types look the same in storage.
    fn alike(&self, a: T, b: T) -> bool {
        match (a, b) {
            (T::Tuple(_), T::Tuple(_)) => {
                let (x, y) = (self.elements(a), self.elements(b));
                x.len() == y.len() && x.into_iter().zip(y).all(|(x, y)| self.alike(x, y))
            }
            _ => a == b && a != T::Any,
        }
    }
    /// A number that orders like the value where two numbers differ. What has
    /// no such number gets zero.
    fn rank(&mut self, v: &Value, at: Span) -> Result<Src> {
        let top = Src::K(1 << 63);
        Ok(match v.t {
            T::Bool | T::Int => v.p[0],
            T::Nat => self.b.bin(Bin::Xor, U64, v.p[0], top),
            T::Wide => v.p[1],
            T::Float => {
                // Both zeros are equal, and every NaN comes last.
                let x = self.b.bin(Bin::Add, Ty::F(64), v.p[0], Src::K(0));
                let bits = self.bits(I64, x);
                let sign = self.b.bin(Bin::Shr, I64, bits, Src::K(63));
                let low = self.b.bin(Bin::And, I64, sign, Src::K(i64::MAX as u64));
                let r = self.b.bin(Bin::Xor, I64, bits, low);
                let d = self.b.reg(I64);
                let end = self.b.label();
                self.b.set(d, r);
                self.b.branch(Bin::Eq, Ty::F(64), x, x, true, end);
                self.b.set(d, Src::K(i64::MAX as u64));
                self.b.mark(end);
                Src::R(d)
            }
            T::Str | T::Bytes => self.lib("_rank_text", std::slice::from_ref(v), at)?.p[0],
            T::Tuple(_) => match self.elements(v.t).first() {
                Some(&t) => {
                    let n = self.parts(t).len();
                    self.rank(&Value::new(t, &cut(v, 0, n)), at)?
                }
                None => Src::K(0),
            },
            _ => Src::K(0),
        })
    }
    /// The value that a missing key gets.
    fn blank(&mut self, t: T) -> Value {
        match t {
            T::List(_) | T::Set(_) | T::Dict(..) => self.empty(t, 0),
            _ => self.zero(t),
        }
    }
    pub fn hash(&mut self, v: &Value, at: Span) -> Result<Src> {
        Ok(match v.t {
            T::Any | T::None => Src::K(0),
            T::Mix(_) => self.mixed_hash(v, at)?,
            T::Int | T::Nat | T::Bool => {
                self.lib("_hash_int", &[Value::new(T::Int, &v.p)], at)?.p[0]
            }
            T::Wide => {
                // Small numbers hash like an int.
                let sign = self.b.bin(Bin::Shr, I64, v.p[0], Src::K(63));
                let high = self.b.bin(Bin::Xor, I64, sign, v.p[1]);
                let high = self
                    .b
                    .bin(Bin::Mul, I64, high, Src::K(0x9e37_79b9_7f4a_7c15));
                let mix = self.b.bin(Bin::Xor, I64, v.p[0], high);
                self.hash(&Value::new(T::Int, &[mix]), at)?
            }
            T::Float => {
                // A whole float is the same key as the int.
                self.lib("_hash_float", std::slice::from_ref(v), at)?.p[0]
            }
            T::Str | T::Bytes => self.lib("_hash_text", std::slice::from_ref(v), at)?.p[0],
            T::Row(_) => {
                let list = self.list_of(v, at)?;
                self.lib("_hash_row", &[list], at)?.p[0]
            }
            T::Opt(_) => {
                let inner = self.inside(v);
                // A present value hashes like a plain one.
                let h = self.hash(&inner, at)?;
                self.b.bin(Bin::Mul, I64, h, v.p[0])
            }
            T::Tuple(_) => {
                let (mut h, mut i) = (Src::K(0), 0);
                for t in self.elements(v.t) {
                    let n = self.parts(t).len();
                    let x = self.hash(&Value::new(t, &cut(v, i, n)), at)?;
                    i += n;
                    let m = self.b.bin(Bin::Mul, U64, h, Src::K(0x9e37_79b9_7f4a_7c15));
                    h = self.b.bin(Bin::Add, U64, m, x);
                }
                let high = self.b.bin(Bin::Shr, U64, h, Src::K(29));
                let h = self.b.bin(Bin::Xor, U64, h, high);
                self.b.bin(Bin::And, U64, h, Src::K(i64::MAX as u64))
            }
            t => {
                let text = format!("{} cannot be a key, use tuple(...)", self.show(t));
                return Err(at.err("E_TYPE", text));
            }
        })
    }
}

pub fn flag(v: bool) -> Value {
    Value::new(T::Bool, &[Src::K(v.into())])
}

/// A value that grows over a loop: min max sum prod any all.
struct Fold<'a> {
    name: &'static str,
    cell: Cell,
    t: T,
    out: Vec<Reg>,
    /// Whether there was any value, and the best key with its type.
    found: Reg,
    key: Option<&'a Node<'a>>,
    best: Vec<Reg>,
    /// What a sum starts with, and what it is when nothing follows.
    start: Value,
    /// What rounding took from a sum, added at the end like CPython does.
    lost: Reg,
    end: u32,
}
impl<'a> Fold<'a> {
    fn new(p: &mut Plain<'a>, name: &str, n: &'a Node<'a>) -> Self {
        let all = ["min", "max", "sum", "prod", "any", "all"];
        let name = all.iter().find(|s| **s == name).unwrap();
        let cell = p.cell_at(n, "fold");
        match *name {
            "any" | "all" => p.join(cell, T::Bool),
            _ => true,
        };
        let t = p.of(cell);
        let out = p.fresh(t);
        for r in &out {
            p.b.set(*r, Src::K((*name == "all").into()));
        }
        let found = p.b.reg(Ty::Bool);
        p.b.set(found, Src::K(0));
        let lost = p.b.reg(F64);
        p.b.set(lost, Src::K(0));
        let end = p.b.label();
        Self {
            name,
            cell,
            t,
            out,
            found,
            key: None,
            best: Vec::new(),
            start: Value::none(),
            lost,
            end,
        }
    }
    fn value(&self) -> Value {
        Value {
            t: self.t,
            p: self.out.iter().map(|r| Src::R(*r)).collect(),
        }
    }
    fn take(&mut self, p: &mut Plain<'a>, v: &Value, n: &'a Node<'a>) -> Result<()> {
        let at = n.span;
        match self.name {
            "any" | "all" => {
                let t = p.truth(v);
                let next = p.b.label();
                let any = self.name == "any";
                p.b.branch(t.0, t.1, t.2, t.3, !any, next);
                p.b.set(self.out[0], Src::K(any.into()));
                p.b.jump(self.end);
                p.b.mark(next);
            }
            "sum" | "prod" => {
                let op = if self.name == "sum" { "+" } else { "*" };
                let v = p.unwrap(v, at);
                let v = p.solo(&v, mix::NUMBER, "R_TYPE", at);
                if !p.numeric(v.t) && !matches!(v.t, T::Any | T::List(_)) {
                    return p.wrong(at, "a number", v.t);
                }
                let t = match v.t {
                    _ if self.start.t == T::Float => T::Float,
                    T::Bool => T::Int,
                    t => t,
                };
                p.merge(self.cell, t, "the sum", at)?;
                if let T::List(_) = self.t {
                    let (old, next) = (self.value(), p.b.label());
                    let fresh = p.b.label();
                    p.b.branch(Bin::Ne, Ty::Bool, Src::R(self.found), Src::K(0), true, next);
                    p.b.set(self.found, Src::K(1));
                    let first = p.empty(self.t, 0);
                    p.extend(&first, &v, at)?;
                    p.hold(&self.out, &first);
                    p.b.jump(fresh);
                    p.b.mark(next);
                    p.extend(&old, &v, at)?;
                    p.b.mark(fresh);
                    return Ok(());
                }
                let old = self.value();
                let r = p.arith(op, &old, &v, at, n)?;
                p.merge(self.cell, r.t, "the sum", at)?;
                if op == "+" {
                    self.round(p, &old, &v, &r);
                }
                if self.t == T::Float {
                    p.b.set(self.found, Src::K(1));
                }
                let r = p.coerce(&r, self.t, at);
                p.hold(&self.out, &r);
            }
            _ => {
                let key = match self.key {
                    Some(f) => p.apply(f, std::slice::from_ref(v))?,
                    None => v.clone(),
                };
                p.merge(self.cell, v.t, "a value", at)?;
                let v = p.coerce(v, self.t, at);
                let keys = p.cell_at(n, "fold key");
                p.merge(keys, key.t, "a key", at)?;
                let kt = p.of(keys);
                let key = p.coerce(&key, kt, at);
                let simple = self.key.is_none();
                if self.best.is_empty() && !simple {
                    self.best = p.fresh(kt);
                }
                let best = if simple { &self.out } else { &self.best };
                let best = Value {
                    t: if simple { self.t } else { kt },
                    p: best.iter().map(|r| Src::R(*r)).collect(),
                };
                let (take, next) = (p.b.label(), p.b.label());
                let none = Src::K(0);
                p.b.branch(Bin::Eq, Ty::Bool, Src::R(self.found), none, true, take);
                let op = if self.name == "min" { "<" } else { ">" };
                let t = p.compare(op, if simple { &v } else { &key }, &best, at)?;
                p.b.branch(t.0, t.1, t.2, t.3, false, next);
                p.b.mark(take);
                p.b.set(self.found, Src::K(1));
                p.hold(&self.out, &v);
                if !simple {
                    p.hold(&self.best, &key);
                }
                p.b.mark(next);
            }
        }
        Ok(())
    }
    fn finish(
        self,
        p: &mut Plain<'a>,
        default: Option<&'a Node<'a>>,
        n: &'a Node<'a>,
    ) -> Result<Value> {
        let at = n.span;
        if let "min" | "max" = self.name {
            if let Some(x) = default {
                let end = p.b.label();
                p.b.branch(Bin::Ne, Ty::Bool, Src::R(self.found), Src::K(0), true, end);
                let v = p.expr(x)?;
                p.merge(self.cell, v.t, "the default", x.span)?;
                let v = p.coerce(&v, self.t, x.span);
                p.hold(&self.out, &v);
                p.b.mark(end);
            } else {
                p.check(
                    Bin::Ne,
                    Ty::Bool,
                    Src::R(self.found),
                    Src::K(0),
                    "R_VALUE",
                    at,
                );
            }
        }
        p.b.mark(self.end);
        if let "sum" | "prod" = self.name {
            return self.total(p, at);
        }
        Ok(self.value())
    }
    /// The result of a sum or a product.
    fn total(self, p: &mut Plain<'a>, at: Span) -> Result<Value> {
        if self.t == T::Any {
            return Ok(self.start);
        }
        let end = p.b.label();
        if let T::List(_) = self.t {
            p.b.branch(Bin::Ne, Ty::Bool, Src::R(self.found), Src::K(0), true, end);
            let none = p.empty(self.t, 0);
            p.hold(&self.out, &none);
            p.b.mark(end);
            return Ok(self.value());
        }
        if p.mask(self.t) & mix::FLOAT != 0 && self.name == "sum" {
            let v = self.value();
            p.float_or(&v, end);
            let lost = Src::R(self.lost);
            // Infinite sums have lost nothing that counts.
            let finite = p.b.bin(Bin::Sub, F64, lost, lost);
            p.b.branch(Bin::Eq, F64, finite, Src::K(0), false, end);
            let x = p.part(&v, mix::FLOAT).p[0];
            let all = p.b.bin(Bin::Add, F64, x, lost);
            let all = p.coerce(&Value::new(T::Float, &[all]), self.t, at);
            p.hold(&self.out, &all);
        }
        p.b.mark(end);
        let v = self.value();
        if self.t != T::Float || self.start.t == T::Float {
            return Ok(v);
        }
        // Without any value the start stays what it was.
        let (mut w, none) = (p.ways(None), p.b.label());
        p.b.branch(
            Bin::Ne,
            Ty::Bool,
            Src::R(self.found),
            Src::K(0),
            false,
            none,
        );
        p.way(&mut w, "", at, &mut |_| Ok(v.clone()))?;
        p.b.mark(none);
        p.way(&mut w, "", at, &mut |_| Ok(self.start.clone()))?;
        p.joined(w, at)
    }
    /// Start a sum or a product.
    fn begin(&mut self, p: &mut Plain<'a>, start: Value, n: &'a Node<'a>) -> Result<()> {
        if let T::List(_) = start.t {
            return self.take(p, &start, n);
        }
        if p.mask(start.t) & mix::FLOAT != 0 {
            p.merge(self.cell, start.t, "the sum", n.span)?;
        }
        self.start = p.keep(&start);
        if p.numeric(self.t) {
            let v = p.coerce(&start, self.t, n.span);
            p.hold(&self.out, &v);
        }
        Ok(())
    }
    /// Collect what an addition of two floats lost.
    fn round(&mut self, p: &mut Plain<'a>, old: &Value, v: &Value, new: &Value) {
        let all = [old, v, new];
        if all.iter().any(|v| p.mask(v.t) & mix::FLOAT == 0) {
            return;
        }
        let skip = p.b.label();
        if old.t == T::Float && self.start.t != T::Float && self.start.p[0] != Src::K(0) {
            p.b.branch(
                Bin::Ne,
                Ty::Bool,
                Src::R(self.found),
                Src::K(0),
                false,
                skip,
            );
        }
        p.float_or(old, skip);
        p.float_or(v, skip);
        let [old, x, new] = all.map(|v| p.part(v, mix::FLOAT).p[0]);
        let sub = Bin::Sub;
        let part = p.b.bin(sub, F64, new, old);
        let rest = p.b.bin(sub, F64, new, part);
        let a = p.b.bin(sub, F64, old, rest);
        let b = p.b.bin(sub, F64, x, part);
        let both = p.b.bin(Bin::Add, F64, a, b);
        let all = p.b.bin(Bin::Add, F64, Src::R(self.lost), both);
        p.b.set(self.lost, all);
        p.b.mark(skip);
    }
}
