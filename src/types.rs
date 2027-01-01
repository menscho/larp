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

    pub fn c(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::U(8) => "uint8_t",
            Self::U(16) => "uint16_t",
            Self::U(32) => "uint32_t",
            Self::U(64) => "uint64_t",
            Self::I(8) => "int8_t",
            Self::I(16) => "int16_t",
            Self::I(32) => "int32_t",
            Self::I(64) => "int64_t",
            Self::F(32) => "float",
            Self::F(64) => "double",
            Self::Bool => "_Bool",
            Self::Unit => "void",
            Self::Named(k) => return format!("T{k}").into(),
            _ => unreachable!("invalid scalar width"),
        }
        .into()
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
            Self::Any(c) => write!(out, "{}", *c as char),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Value,
    Read,
    Write,
    List,
    Dict,
}

pub struct Param<'a> {
    pub name: &'a str,
    pub ty: Ty,
    pub mode: Mode,
}

impl Param<'_> {
    pub fn c(&self, i: usize) -> String {
        let c = self.ty.c();
        match self.mode {
            Mode::Value => format!("{c} p{i}"),
            Mode::Read if self.ty == Ty::Bool => {
                format!("const uint8_t *p{i}, uint64_t n{i}, uint64_t bit{i}")
            }
            Mode::Write if self.ty == Ty::Bool => {
                format!("uint8_t *restrict p{i}, uint64_t n{i}, uint64_t bit{i}")
            }
            Mode::Read => format!("const {c} *p{i}, uint64_t n{i}"),
            _ => format!("{c} *restrict p{i}, uint64_t n{i}"),
        }
    }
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
const EFFECTS: [(u16, &str); 9] = [
    (INPUT, "in"),
    (OUTPUT, "out"),
    (RANDOM, "random"),
    (UI, "ui"),
    (FS, "fs"),
    (NET, "net"),
    (VAULT, "vault"),
    (TASK, "task"),
    (ARGS, "args"),
];
pub const TEXT: u32 = 1;
pub const JSON: u32 = 2;
pub const FILES: u32 = 4;
pub const HTTP: u32 = 8;
pub const SQL: u32 = 16;
pub const PACK: u32 = 32;
pub const KEYS: u32 = 64;
pub const THREADS: u32 = 128;
pub const DESKTOP: u32 = 256;
pub const GPU: u32 = 512;
pub const WINDOWS: u32 = FILES | HTTP | SQL | PACK | KEYS | THREADS | DESKTOP | GPU;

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
    /// What this instance of a generic function stands for.
    pub binds: Binds,
}

/// Names that no function or type can take.
pub const CORE: &[&str] = &[
    "struct", "enum", "result", "import", "fn", "test", "let", "var", "set", "buf", "get", "put",
    "len", "if", "do", "for", "while", "break", "continue", "assert", "read", "write", "print",
    "and", "or", "not", "min", "max", "slice",
];

/// Further built-in names. A function of the program with that name wins.
pub const SOFT: &[&str] = &[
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

impl<'a> Function<'a> {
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
                binds: vec![],
            });
        }
        let ("fn", [id, arguments, output, mut_body @ ..]) = (head, args) else {
            return Err(node.span.err(
                "E_TOP",
                "expected (fn name ((arg type) ...) result body...) or (test name body...)",
            ));
        };
        let name = id.name()?;
        if CORE.contains(&name) || Ty::parse(name).is_some() {
            let text = format!("'{name}' is built in, choose another function name");
            return Err(id.span.err("E_NAME", text));
        }
        let letter = |n: &Node| match n.atom().ok()?.as_bytes() {
            [c @ b'A'..=b'Z'] if types.at(n).is_err() => Some(Ty::Any(*c)),
            _ => None,
        };
        let stored = |n| letter(n).map_or_else(|| types.stored(n), Ok);
        let mut params = Vec::<Param>::new();
        for p in arguments.list()? {
            let [arg, t] = p.list()? else {
                return Err(p.span.err("E_PARAM", "expected (name type)"));
            };
            let a = arg.name()?;
            if params.iter().any(|x| x.name == a) {
                return Err(arg.span.err("E_DUP", format!("duplicate parameter {a}")));
            }
            if params.len() >= 64 {
                return Err(arg.span.err("E_LIMIT", "maximum 64 parameters"));
            }
            let (ty, mode) = match &t.form {
                Form::List(v) => match v.as_ref() {
                    [m, ty] if m.is("ro") => (stored(ty)?, Mode::Read),
                    [m, ty] if m.is("rw") => (stored(ty)?, Mode::Write),
                    [m, ty] if m.is("list") => (stored(ty)?, Mode::List),
                    _ => {
                        return Err(t
                            .span
                            .err("E_PARAM", "expected (ro T), (rw T), (list T) or dict"));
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
        let ret = letter(output).map_or_else(|| types.at(output), Ok)?;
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
            let mut mask = 0;
            for x in &items[1..] {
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
            allow = Some(mask);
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
            ..*self
        }
    }
    /// The name, with the types of an instance behind it.
    pub fn label(&self, records: &Records) -> String {
        let types = self.binds.iter().map(|b| format!(":{}", records.name(b.1)));
        self.name.to_owned() + &types.collect::<String>()
    }

    pub fn prototype(&self, index: usize) -> String {
        let args = if self.params.is_empty() {
            "void".into()
        } else {
            self.params
                .iter()
                .enumerate()
                .map(|(i, p)| p.c(i))
                .collect::<Vec<_>>()
                .join(", ")
        };
        format!("static {} f{index}({args})", self.ret.c())
    }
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

// Only validated and re-encoded numbers enter the generated C.
pub fn literal(raw: &str, expected: Option<Ty>, span: Span, emit: bool) -> Result<(Ty, String)> {
    let (ty, bits) = number(raw, expected, span)?;
    let text = match ty {
        _ if !emit => String::new(),
        Ty::F(32) => format!("{:e}f", f32::from_bits(bits as u32)),
        Ty::F(_) => format!("{:e}", f64::from_bits(bits)),
        _ => format!("(({}){bits}ULL)", ty.c()),
    };
    Ok((ty, text))
}

/// What a statement before the last one is asked for. The result of an
/// operation with a purpose of its own can be ignored, others are mistakes.
pub fn statement(n: &Node) -> Option<Ty> {
    let heads = ["copy", "slot", "push", "pop", "if", "do", "cond"];
    n.call()
        .is_ok_and(|(op, _)| heads.contains(&op))
        .then_some(Ty::Unit)
}

/// Whether control never comes back from a form. `own` tells which names are
/// functions of the program.
pub fn leaves(n: &Node, own: &impl Fn(&str) -> bool) -> bool {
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
