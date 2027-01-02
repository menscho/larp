use crate::records::Records;
use crate::syntax::{Form, Node, Result, Span, character};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ty {
    U(u8),
    I(u8),
    F(u8),
    Bool,
    Unit,
    Named(u16),
    Box(u16),
    Shared(u16),
    /// The letter for a type in the signature of a generic function.
    Any(u8),
}
pub const U64: Ty = Ty::U(64);
pub const I32: Ty = Ty::I(32);
pub const I64: Ty = Ty::I(64);

impl Ty {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "u8" => Self::U(8),
            "u16" => Self::U(16),
            "u32" => Self::U(32),
            "u64" => U64,
            "i8" => Self::I(8),
            "i16" => Self::I(16),
            "i32" => I32,
            "i64" => Self::I(64),
            "f32" => Self::F(32),
            "f64" => Self::F(64),
            "bool" => Self::Bool,
            "void" => Self::Unit,
            _ => return None,
        })
    }

    /// The name in the source of a scalar type.
    pub fn word(self) -> Option<&'static str> {
        let all = [
            "u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64", "f32", "f64", "bool",
        ];
        all.into_iter().find(|s| Self::parse(s) == Some(self))
    }

    pub fn at(n: &Node) -> Result<Self> {
        Self::parse(n.atom()?).ok_or_else(|| n.span.err("E_TYPE", "unknown scalar type"))
    }

    pub fn scalar(n: &Node) -> Result<Self> {
        match Self::at(n)? {
            Self::Unit => Err(n.span.err("E_TYPE", "void cannot be stored")),
            t => Ok(t),
        }
    }

    pub fn bits(self) -> u8 {
        match self {
            Self::U(n) | Self::I(n) | Self::F(n) => n,
            _ => 8,
        }
    }
    pub fn integer(self) -> bool {
        matches!(self, Self::I(_) | Self::U(_))
    }
    pub fn float(self) -> bool {
        matches!(self, Self::F(_))
    }
    pub fn numeric(self) -> bool {
        self.integer() || self.float()
    }
    pub fn object(self) -> Option<Ty> {
        match self {
            Self::Box(k) | Self::Shared(k) => Some(Self::Named(k)),
            _ => None,
        }
    }
    pub fn header(self) -> u64 {
        if matches!(self, Self::Shared(_)) {
            8
        } else {
            0
        }
    }

    pub fn expect(self, expected: Self, span: Span) -> Result<()> {
        if self != expected {
            return Err(span.err("E_TYPE", crate::diagnose::mismatch(expected, self)));
        }
        Ok(())
    }
}

impl std::fmt::Display for Ty {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::U(n) => write!(out, "u{n}"),
            Self::I(n) => write!(out, "i{n}"),
            Self::F(n) => write!(out, "f{n}"),
            Self::Bool => out.write_str("bool"),
            Self::Unit => out.write_str("void"),
            Self::Named(k) => write!(out, "type#{k}"),
            Self::Box(k) => write!(out, "(box type#{k})"),
            Self::Shared(k) => write!(out, "(shared type#{k})"),
            Self::Any(c) => write!(out, "{}", *c as char),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Value,
    /// The address of the fields of an object that the callee can only read.
    Look,
    Read,
    Write,
    List,
    /// A list with shared objects that the callee can only read.
    Items,
    Dict,
    Map,
}

pub struct Param<'a> {
    pub name: &'a str,
    pub ty: Ty,
    pub mode: Mode,
}

pub const INPUT: u16 = 1;
pub const OUTPUT: u16 = 2;
pub const RANDOM: u16 = 4;
pub const UI: u16 = 8;
pub const FS: u16 = 16;
pub const NET: u16 = 32;
pub const VAULT: u16 = 64;
pub const TASK: u16 = 128;
pub const ARGS: u16 = 256;
/// A declared function of a library, which nothing here can check.
pub const NATIVE: u16 = 512;
pub const TIME: u16 = 1024;
const EFFECTS: [(u16, &str); 11] = [
    (INPUT, "in"),
    (OUTPUT, "out"),
    (RANDOM, "random"),
    (UI, "ui"),
    (FS, "fs"),
    (NET, "net"),
    (VAULT, "vault"),
    (TASK, "task"),
    (ARGS, "args"),
    (NATIVE, "native"),
    (TIME, "time"),
];
/// What a program needs from its target besides effects. `SYSTEM` stands for
/// services that only Windows has.
pub const THREADS: u8 = 1;
pub const CRYPTO: u8 = 2;
pub const SYSTEM: u8 = 4;

pub fn effects(bits: u16) -> Vec<&'static str> {
    let used = EFFECTS.into_iter().filter(|(bit, _)| bits & bit != 0);
    used.map(|(_, name)| name).collect()
}

/// The wrapping operator behind a checked one such as `+!`.
pub fn checked(op: &str) -> Option<&str> {
    op.strip_suffix('!')
        .filter(|base| matches!(*base, "+" | "-" | "*"))
}

/// The binary operator behind an update such as `+=`.
pub fn update(op: &str) -> Option<&str> {
    let base = op.strip_suffix('=')?;
    matches!(
        base,
        "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>"
    )
    .then_some(base)
}

/// The body of a function. An instance of a generic one has its own.
pub enum Code<'a> {
    Source(&'a [Node<'a>]),
    Own(Box<[Node<'a>]>),
}
impl<'a> std::ops::Deref for Code<'a> {
    type Target = [Node<'a>];
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Source(body) => body,
            Self::Own(body) => body,
        }
    }
}

/// What a library function receives for a parameter of its declaration.
#[derive(Clone, Copy, PartialEq)]
pub enum Pass {
    /// A value, or the address of a buffer.
    Plain(usize),
    /// The address of a text that ends with a zero.
    Text(usize),
    /// The number of elements in a buffer.
    Len(usize),
}

/// A function of a library, in place of a body.
pub struct Native<'a> {
    pub library: &'a str,
    pub symbol: &'a str,
    pub args: Vec<Pass>,
}

/// The type behind each letter of a generic function.
pub type Binds = Vec<(u8, Ty)>;

/// Copy a form with types in place of the letters.
fn bound<'a>(n: &Node<'a>, binds: &Binds, records: &'a Records) -> Node<'a> {
    let form = match &n.form {
        Form::Atom(s) => {
            let hit = binds.iter().find(|b| s.as_bytes() == [b.0]);
            Form::Atom(hit.map_or(s, |b| records.word(b.1)))
        }
        Form::Text(s) => Form::Text(s.clone()),
        Form::List(v) => Form::List(v.iter().map(|n| bound(n, binds, records)).collect()),
    };
    Node { form, span: n.span }
}

pub struct Function<'a> {
    pub name: &'a str,
    pub span: Span,
    pub params: Vec<Param<'a>>,
    pub ret: Ty,
    pub allow: Option<u16>,
    pub body: Code<'a>,
    pub test: bool,
    pub script: bool,
    pub native: Option<Native<'a>>,
    /// The module of the built-in library that defines it.
    pub module: Option<&'static str>,
    /// What this instance of a generic function stands for.
    pub binds: Binds,
}

/// Names that no function or type can take.
pub const CORE: &[&str] = &[
    "struct", "enum", "result", "import", "extern", "fn", "test", "let", "var", "set", "buf",
    "get", "put", "len", "if", "do", "for", "while", "break", "continue", "assert", "read",
    "write", "print", "and", "or", "not", "min", "max", "slice",
];

/// Further built-in names. A function of the program with that name wins.
pub const SOFT: &[&str] = &[
    "box",
    "shared",
    "unbox",
    "flush",
    "neg",
    "bitnot",
    "popcnt",
    "ctz",
    "clz",
    "count_eq",
    "for_u64",
    "window",
    "aes_seal",
    "aes_open",
    "sha256",
    "hmac_sha256",
    "random_bytes",
    "print_hex",
    "wipe",
];

/// The name of a new function.
fn free<'a>(id: &'a Node) -> Result<&'a str> {
    let name = id.name()?;
    if CORE.contains(&name) || Ty::parse(name).is_some() {
        let text = format!("'{name}' is built in, choose another function name");
        return Err(id.span.err("E_NAME", text));
    }
    Ok(name)
}

/// The name of a parameter, which the others must not have, and its type.
fn parameter<'a>(p: &'a Node<'a>, others: &mut Vec<&'a str>) -> Result<(&'a str, &'a Node<'a>)> {
    let [arg, ty] = p.list()? else {
        return Err(p.span.err("E_PARAM", "expected (name type)"));
    };
    let name = arg.name()?;
    if others.contains(&name) {
        return Err(arg.span.err("E_DUP", format!("duplicate parameter {name}")));
    }
    if others.len() >= 64 {
        return Err(arg.span.err("E_LIMIT", "maximum 64 parameters"));
    }
    others.push(name);
    Ok((name, ty))
}

fn mask(names: &[Node]) -> Result<u16> {
    let mut mask = 0;
    for x in names {
        let name = x.atom()?;
        let Some(&(bit, _)) = EFFECTS.iter().find(|e| e.1 == name) else {
            let known = EFFECTS.map(|e| e.1).join(", ");
            return Err(x
                .span
                .err("E_EFFECT", format!("unknown effect, use {known}")));
        };
        if mask & bit != 0 {
            return Err(x.span.err("E_DUP", "duplicate effect"));
        }
        mask |= bit;
    }
    Ok(mask)
}

impl<'a> Function<'a> {
    /// The functions of (extern LIBRARY (NAME [SYMBOL] PARAMS RESULT) ...). A
    /// module of the built-in library also names their effects.
    pub fn natives(
        node: &'a Node<'a>,
        types: &Records,
        module: Option<&'static str>,
        out: &mut Vec<Self>,
    ) -> Result<()> {
        let usage = "use (extern \"LIBRARY\" (NAME [\"SYMBOL\"] ((ARG TYPE) ...) RESULT) ...)";
        let (_, [library, rest @ ..]) = node.call()? else {
            return Err(node.span.err("E_EXTERN", usage));
        };
        let plain = |n: &'a Node| match &n.form {
            Form::Text(s)
                if (1..=128).contains(&s.len())
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-@?$".contains(&c)) =>
            {
                Ok(&**s)
            }
            _ => Err(n
                .span
                .err("E_EXTERN", "expected a file name or symbol as text")),
        };
        let library = plain(library)?;
        let first = rest.iter().position(|n| n.list().is_ok());
        let (effects, functions) = rest.split_at(first.unwrap_or(rest.len()));
        let allow = match (module, effects) {
            (None, [n, ..]) => {
                let text = "a declared function always has the effect native";
                return Err(n.span.err("E_EFFECT", text));
            }
            (None, []) => NATIVE,
            (Some(_), names) => mask(names)?,
        };
        if functions.is_empty() {
            return Err(node.span.err("E_EXTERN", usage));
        }
        for f in functions {
            let (id, symbol, arguments, ret) = match f.list()? {
                [id, arguments, ret] => (id, free(id)?, arguments, ret),
                [id, symbol, arguments, ret] => (id, plain(symbol)?, arguments, ret),
                _ => return Err(f.span.err("E_EXTERN", usage)),
            };
            let (params, args) = passed(arguments, types)?;
            let name = free(id)?;
            if name == "main" {
                return Err(id.span.err("E_MAIN", "the entry cannot be in a library"));
            }
            out.push(Self {
                name,
                span: id.span,
                params,
                ret: Ty::at(ret)?,
                allow: Some(allow),
                body: Code::Source(&[]),
                test: false,
                script: false,
                native: Some(Native {
                    library,
                    symbol,
                    args,
                }),
                module,
                binds: vec![],
            });
        }
        Ok(())
    }

    pub fn parse(node: &'a Node, types: &Records) -> Result<Self> {
        let (head, args) = node.call()?;
        if let ("test", [id, body @ ..]) = (head, args) {
            if body.is_empty() {
                return Err(node
                    .span
                    .err("E_TEST", "test must end in a bool expression"));
            }
            return Ok(Self {
                name: id.name()?,
                span: id.span,
                params: vec![],
                ret: Ty::Bool,
                allow: Some(0),
                body: Code::Source(body),
                test: true,
                script: false,
                native: None,
                module: None,
                binds: vec![],
            });
        }
        let ("fn", [id, arguments, output, mut_body @ ..]) = (head, args) else {
            return Err(node.span.err(
                "E_TOP",
                "expected (fn name ((arg type) ...) result body...) or (test name body...)",
            ));
        };
        let name = free(id)?;
        let letter = |n: &Node| match n.atom().ok()?.as_bytes() {
            [c @ b'A'..=b'Z'] if types.at(n).is_err() => Some(Ty::Any(*c)),
            _ => None,
        };
        let stored = |n| letter(n).map_or_else(|| types.stored(n), Ok);
        let (mut params, mut names) = (Vec::new(), Vec::new());
        for p in arguments.list()? {
            let (a, t) = parameter(p, &mut names)?;
            let (ty, mode) = match &t.form {
                Form::List(v) => match v.as_ref() {
                    [m, t]
                        if m.is("ro")
                            && let Ok(("box" | "shared", [s])) = t.call() =>
                    {
                        (types.handle("box", types.at(s)?, t.span)?, Mode::Look)
                    }
                    [m, t]
                        if m.is("rw")
                            && let Ok(("box" | "shared", _)) = t.call() =>
                    {
                        let text = "(box S) and (shared S) already permit changes, leave out rw";
                        return Err(t.span.err("E_PARAM", text));
                    }
                    [m, t]
                        if m.is("ro")
                            && let Ok(("list", [item])) = t.call() =>
                    {
                        let ty = types.list_item(item)?;
                        if !types.managed(ty) {
                            let text = "use (ro T) to read a list without shared objects";
                            return Err(t.span.err("E_PARAM", text));
                        }
                        (ty, Mode::Items)
                    }
                    [m, ty] if m.is("ro") => (stored(ty)?, Mode::Read),
                    [m, ty] if m.is("rw") => (stored(ty)?, Mode::Write),
                    [m, ty] if m.is("dict") => (stored(ty)?, Mode::Map),
                    [m, ty] if m.is("list") => (
                        letter(ty).map_or_else(|| types.list_item(ty), Ok)?,
                        Mode::List,
                    ),
                    [m, _] if m.is("box") || m.is("shared") => (types.signature(t)?, Mode::Value),
                    _ => {
                        return Err(t.span.err(
                            "E_PARAM",
                            "expected (ro T), (rw T), (list T), dict, (dict T), (box S), (shared S) or (ro (box S))",
                        ));
                    }
                },
                _ if t.is("dict") => (Ty::U(8), Mode::Dict),
                _ => {
                    let ty = letter(t).map_or_else(|| types.at(t), Ok)?;
                    if ty == Ty::Unit {
                        return Err(t.span.err("E_TYPE", "void parameter"));
                    }
                    (ty, Mode::Value)
                }
            };
            params.push(Param { name: a, ty, mode });
        }
        let ret = letter(output).map_or_else(|| types.signature(output), Ok)?;
        if matches!(ret, Ty::Any(_)) && params.iter().all(|p| p.ty != ret) {
            let text = format!("a parameter must use {ret} too, or the type is unknown");
            return Err(output.span.err("E_TYPE", text));
        }
        if name == "main" && (!params.is_empty() || ret != I32) {
            return Err(node
                .span
                .err("E_MAIN", "entry must be (fn main () i32 ...)"));
        }
        let mut body = mut_body;
        let mut allow = None;
        if let Some(first) = body.first()
            && let Form::List(items) = &first.form
            && items.first().is_some_and(|x| x.is("!"))
        {
            allow = Some(mask(&items[1..])?);
            body = &body[1..];
        }
        if body.is_empty() {
            return Err(node.span.err("E_BODY", "function needs a body"));
        }
        Ok(Self {
            name,
            span: id.span,
            params,
            ret,
            allow,
            body: Code::Source(body),
            test: false,
            script: false,
            native: None,
            module: None,
            binds: vec![],
        })
    }

    pub fn generic(&self) -> bool {
        self.params.iter().any(|p| matches!(p.ty, Ty::Any(_)))
    }
    /// The same function for chosen types.
    pub fn instance(&self, binds: &Binds, records: &'a Records) -> Self {
        let params = self.params.iter().map(|p| Param {
            ty: resolve(p.ty, binds),
            ..*p
        });
        Self {
            params: params.collect(),
            ret: resolve(self.ret, binds),
            body: Code::Own(self.body.iter().map(|n| bound(n, binds, records)).collect()),
            binds: binds.clone(),
            native: None,
            ..*self
        }
    }
    /// The name, with the types of an instance behind it.
    pub fn label(&self, records: &Records) -> String {
        let types = self.binds.iter().map(|b| format!(":{}", records.name(b.1)));
        self.name.to_owned() + &types.collect::<String>()
    }
}

/// The parameters that a caller writes, and what the library gets for them.
fn passed<'a>(arguments: &'a Node<'a>, types: &Records) -> Result<(Vec<Param<'a>>, Vec<Pass>)> {
    let (mut params, mut names) = (Vec::<Param>::new(), Vec::new());
    let mut args = Vec::new();
    let mut lengths = Vec::new();
    for p in arguments.list()? {
        let (name, t) = parameter(p, &mut names)?;
        let k = params.len();
        let (ty, mode, pass) = match &t.form {
            Form::List(v) => match v.as_ref() {
                [m, ty] if m.is("ro") => (types.stored(ty)?, Mode::Read, Pass::Plain(k)),
                [m, t] if m.is("rw") => {
                    let ty = types.stored(t)?;
                    if !types.open(ty) {
                        let text = "a library could write a value that bool and enum do not have";
                        return Err(t.span.err("E_TYPE", text));
                    }
                    (ty, Mode::Write, Pass::Plain(k))
                }
                [m, ty] if m.is("text") && (ty.is("u8") || ty.is("u16")) => {
                    (Ty::at(ty)?, Mode::Read, Pass::Text(k))
                }
                [m, of] if m.is("len") => {
                    // The buffer can come later.
                    lengths.push((args.len(), of));
                    args.push(Pass::Len(0));
                    continue;
                }
                _ => {
                    let text = "expected (ro T), (rw T), (text u8), (text u16) or (len PARAM)";
                    return Err(t.span.err("E_PARAM", text));
                }
            },
            _ => (Ty::scalar(t)?, Mode::Value, Pass::Plain(k)),
        };
        params.push(Param { name, ty, mode });
        args.push(pass);
    }
    for (at, of) in lengths {
        let name = of.name()?;
        let k = (params.iter()).position(|p| p.name == name && p.mode != Mode::Value);
        let text = "expected another parameter that is a buffer";
        args[at] = Pass::Len(k.ok_or_else(|| of.span.err("E_PARAM", text))?);
    }
    Ok((params, args))
}

/// What a type in a generic signature stands for, or itself.
pub fn resolve(ty: Ty, binds: &Binds) -> Ty {
    let hit = binds.iter().find(|b| ty == Ty::Any(b.0));
    hit.map_or(ty, |b| b.1)
}

pub fn int_literal(raw: &str) -> Option<i128> {
    if let Some(hex) = raw.strip_prefix("0x") {
        // The standard parser would also accept a sign after the prefix.
        hex.bytes()
            .all(|c| c.is_ascii_hexdigit())
            .then(|| i128::from_str_radix(hex, 16).ok())?
    } else if let Some((c, _)) = character(raw) {
        Some(c.into())
    } else {
        raw.parse().ok()
    }
}

/// Whether an atom is a number or character rather than a name.
pub fn is_literal(s: &str) -> bool {
    matches!(s.as_bytes()[0], b'0'..=b'9' | b'-' | b'\'')
}

/// A type before the optional sizes gives each key a value.
pub fn dict_args<'a>(args: &'a [Node<'a>]) -> (Option<&'a Node<'a>>, &'a [Node<'a>]) {
    match args {
        [t, rest @ ..] if t.atom().is_ok_and(|s| !is_literal(s)) => (Some(t), rest),
        _ => (None, args),
    }
}

/// A leading literal can take its type from a name or explicit cast on the right.
/// Looking at syntax avoids reordering evaluation or checking an effect twice.
pub fn operand(
    a: &Node,
    b: &Node,
    want: Option<Ty>,
    own: impl FnOnce(&str) -> bool,
    local: impl FnOnce(&str) -> Option<Ty>,
) -> Option<Ty> {
    if want.is_some_and(Ty::numeric) || !a.atom().is_ok_and(is_literal) {
        return want;
    }
    let ty = match b.call() {
        Ok(("lookup", [id, _, _])) if !own("lookup") => id.atom().ok().and_then(local),
        Ok(("get", [id, _])) => id.atom().ok().and_then(local),
        Ok((cast, [_])) => Ty::parse(cast),
        _ => b.atom().ok().and_then(local),
    };
    ty.filter(|t| t.numeric()).or(want)
}

/// Type and round a numeric literal once. Floats are returned as bits.
pub fn number(raw: &str, expected: Option<Ty>, span: Span) -> Result<(Ty, u64)> {
    let bad = || {
        let text = match expected {
            Some(t @ Ty::U(_)) if raw.starts_with('-') => {
                format!("{t} has no negative values, subtract instead of using '{raw}'")
            }
            Some(t) if t.numeric() => format!("'{raw}' is not a valid {t}"),
            _ => format!("invalid or out-of-range numeric literal '{raw}'"),
        };
        span.err("E_NUMBER", text)
    };
    let floating =
        !raw.starts_with("0x") && !raw.starts_with('\'') && raw.contains(['.', 'e', 'E']);
    let ty = expected.filter(|t| t.numeric()).unwrap_or_else(|| {
        if floating {
            Ty::F(64)
        } else if raw.starts_with('-') {
            Ty::I(64)
        } else if raw.starts_with('\'') {
            Ty::U(8)
        } else {
            U64
        }
    });
    if ty == Ty::F(32) {
        let n = raw.parse::<f32>().ok().filter(|n| n.is_finite());
        return Ok((ty, n.ok_or_else(bad)?.to_bits().into()));
    }
    if ty == Ty::F(64) {
        let n = raw.parse::<f64>().ok().filter(|n| n.is_finite());
        return Ok((ty, n.ok_or_else(bad)?.to_bits()));
    }
    let n = int_literal(raw).ok_or_else(bad)?;
    let min = if matches!(ty, Ty::I(_)) {
        -(1i128 << (ty.bits() - 1))
    } else {
        0
    };
    if n < min || n >= min + (1i128 << ty.bits()) {
        return Err(bad());
    }
    Ok((ty, n as u64))
}

/// What a statement before the last one is asked for. The result of an
/// operation with a purpose of its own can be ignored, others are mistakes.
pub fn statement(n: &Node) -> Option<Ty> {
    let heads = ["copy", "slot", "push", "pop", "if", "do", "cond"];
    n.call()
        .is_ok_and(|(op, _)| heads.contains(&op))
        .then_some(Ty::Unit)
}

/// Only a direct assignment can replace a shared binding. Calls borrow it.
pub fn rebinds(nodes: &[Node], name: &str) -> bool {
    nodes.iter().any(|n| match &n.form {
        Form::List(v) => {
            matches!(v.as_ref(), [op, id, _] if op.is("set") && id.is(name)) || rebinds(v, name)
        }
        _ => false,
    })
}

/// Whether control never comes back from a form. `own` tells which names are
/// functions of the program.
pub fn leaves(n: &Node, own: &dyn Fn(&str) -> bool) -> bool {
    fn breaks(n: &Node) -> bool {
        n.list()
            .is_ok_and(|v| v.first().is_some_and(|op| op.is("break")) || v.iter().any(breaks))
    }
    let Ok((op, args)) = n.call() else {
        return false;
    };
    match (op, args) {
        ("return" | "exit" | "break" | "continue", _) => !own(op),
        ("assert", [x]) => x.is("false"),
        (crate::expand::COVERED, _) => true,
        ("do", [.., last]) => leaves(last, own),
        ("if", [_, a, b]) => leaves(a, own) && leaves(b, own),
        ("cond", clauses) if !own(op) => {
            let last = |c: &Node| c.list().is_ok_and(|c| leaves(&c[c.len() - 1], own));
            clauses.iter().all(last) && closed(clauses)
        }
        ("while", [test, body @ ..]) => test.is("true") && !body.iter().any(breaks),
        _ => false,
    }
}
/// What a form can evaluate to, if it only selects between single forms.
pub fn choices<'a>(n: &'a Node<'a>) -> Option<Vec<&'a Node<'a>>> {
    match n.call().ok()? {
        ("if", [_, a, b]) => Some(vec![a, b]),
        ("cond", clauses) if closed(clauses) => {
            let last = |c: &'a Node<'a>| match c.list().ok()? {
                [_, x] => Some(x),
                _ => None,
            };
            clauses.iter().map(last).collect()
        }
        ("do", [keep, x]) if crate::expand::kept(keep) => choices(x),
        _ => None,
    }
}
/// Whether one clause always applies.
pub fn closed(clauses: &[Node]) -> bool {
    let last = clauses.last().and_then(|c| c.list().ok());
    last.is_some_and(|c| c.first().is_some_and(|test| test.is("else")))
}
/// A literal beside a statement stands for doing nothing.
pub fn idle(n: &Node) -> bool {
    n.atom()
        .is_ok_and(|s| is_literal(s) || matches!(s, "true" | "false"))
}

/// The type that a literal takes under a square root.
pub fn root(expected: Option<Ty>) -> Option<Ty> {
    expected.filter(|t| t.float()).or(Some(Ty::F(64)))
}
