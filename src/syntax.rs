use crate::json::{self, Value, json};

#[derive(Debug, Clone, Copy, Default)]
pub struct Span {
    // Sources are capped at 4 MiB before the first node is parsed.
    pub start: u32,
    pub end: u32,
}

#[derive(Debug)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    /// Independent errors in other functions.
    pub more: Vec<Diagnostic>,
    /// The file and text that the span refers to, unless it is the entry.
    pub place: Option<Box<(String, String)>>,
}

/// Keep successful results small, including in recursive calls.
pub type Error = Box<Diagnostic>;
pub type Result<T> = std::result::Result<T, Error>;

impl Span {
    #[cold]
    #[inline(never)]
    pub fn err(self, code: &'static str, message: impl Into<String>) -> Error {
        Box::new(Diagnostic {
            code,
            message: message.into(),
            span: self,
            more: Vec::new(),
            place: None,
        })
    }
}

impl Diagnostic {
    pub fn json(&self, source: &str) -> Value {
        let start = (self.span.start as usize).min(source.len());
        let (line, col) = position(source, start);
        json!({"code":self.code,"message":self.message,"start":start,"end":self.span.end,
               "line":line,"column":col})
    }
}

/// The source line around a byte position, shortened for one glance.
pub fn line(source: &str, at: usize) -> String {
    let at = source.floor_char_boundary(at.min(source.len()));
    let start = source[..at].rfind('\n').map_or(0, |i| i + 1);
    let stop = source[at..].find('\n').map_or(source.len(), |i| at + i);
    let from = source.ceil_char_boundary(at.saturating_sub(80).max(start));
    let to = source.floor_char_boundary((at + 80).min(stop));
    source[from..to].trim().to_owned()
}

/// Line and byte column, both from one.
pub fn position(source: &str, at: usize) -> (usize, usize) {
    let prefix = &source.as_bytes()[..at.min(source.len())];
    let line = 1 + prefix.iter().filter(|&&c| c == b'\n').count();
    (
        line,
        1 + prefix.iter().rev().take_while(|&&c| c != b'\n').count(),
    )
}

#[derive(Debug)]
pub struct Node<'src> {
    pub span: Span,
    pub form: Form<'src>,
}

#[derive(Debug)]
pub enum Form<'src> {
    // Atoms are contiguous UTF-8 ranges in the input. Only escaped text needs decoding.
    Atom(&'src str),
    Text(Box<str>),
    List(Box<[Node<'src>]>),
}

impl<'src> Node<'src> {
    pub fn is(&self, s: &str) -> bool {
        matches!(self.form, Form::Atom(a) if a == s)
    }

    pub fn atom(&self) -> Result<&str> {
        match &self.form {
            Form::Atom(a) => Ok(a),
            _ => Err(self.span.err("E_ATOM", "expected a name or number")),
        }
    }

    pub fn name(&self) -> Result<&str> {
        let s = self.atom()?;
        if s.len() > 128
            || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || s.as_bytes()[0].is_ascii_digit()
            || matches!(s, "true" | "false")
        {
            return Err(self
                .span
                .err("E_NAME", "expected [a-zA-Z_][a-zA-Z0-9_]* (max 128 bytes)"));
        }
        Ok(s)
    }

    pub fn list(&self) -> Result<&[Node<'src>]> {
        match &self.form {
            Form::List(items) => Ok(items),
            _ => Err(self.span.err("E_LIST", "expected a parenthesized form")),
        }
    }

    pub fn call(&self) -> Result<(&str, &[Node<'src>])> {
        let (head, args) = self
            .list()?
            .split_first()
            .ok_or_else(|| self.span.err("E_HEAD", "empty form needs an operator"))?;
        Ok((head.atom()?, args))
    }

    pub fn compact(&self, out: &mut String) {
        match &self.form {
            Form::Atom(s) => out.push_str(s),
            Form::Text(s) => json::quote(s, out),
            Form::List(items) => {
                out.push('(');
                for (i, n) in items.iter().enumerate() {
                    if i > 0
                        && !matches!(n.form, Form::List(_))
                        && !matches!(items[i - 1].form, Form::List(_))
                    {
                        out.push(' ');
                    }
                    n.compact(out);
                }
                out.push(')');
            }
        }
    }
}

pub fn compact(nodes: &[Node]) -> String {
    let mut out = String::new();
    for form in nodes {
        form.compact(&mut out);
    }
    out
}

/// The value and source length of a character literal at the start of `text`.
pub fn character(text: &str) -> Option<(u8, usize)> {
    let b = text.as_bytes();
    if b.first() != Some(&b'\'') {
        return None;
    }
    let (value, n) = match (b.get(1)?, b.get(2)?) {
        (b'\\', c) => {
            let v = match c {
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'0' => 0,
                b'\\' | b'\'' | b'"' => *c,
                _ => return None,
            };
            (v, 3)
        }
        (c, _) if (32..127).contains(c) && *c != b'\'' => (*c, 2),
        _ => return None,
    };
    (b.get(n) == Some(&b'\'')).then_some((value, n + 1))
}

struct Parser<'s> {
    src: &'s str,
    pos: usize,
    count: usize,
}

impl<'s> Parser<'s> {
    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn skip(&mut self) {
        loop {
            match self.peek() {
                Some(b';') => {
                    while !matches!(self.peek(), None | Some(b'\n')) {
                        self.pos += 1;
                    }
                }
                Some(c) if c.is_ascii_whitespace() => self.pos += 1,
                _ => break,
            }
        }
    }

    // Most operators have at most three operands. Allocate exactly one
    // slice for them without growing or shrinking a temporary vector.
    fn list(&mut self, depth: usize, here: Span) -> Result<Box<[Node<'s>]>> {
        macro_rules! next {
            ($($seen:ident),*) => {{
                self.skip();
                match self.peek() {
                    Some(b')') => {self.pos+=1;return Ok(Box::new([$($seen),*]));}
                    None => return Err(here.err("E_PAREN","missing ')' for this '('")),
                    _ => self.node(depth)?,
                }
            }}
        }
        let a = next!();
        let b = next!(a);
        let c = next!(a, b);
        let d = next!(a, b, c);
        let e = next!(a, b, c, d);
        let mut items = Vec::with_capacity(8);
        items.extend([a, b, c, d, e]);
        loop {
            self.skip();
            match self.peek() {
                Some(b')') => {
                    self.pos += 1;
                    return Ok(items.into_boxed_slice());
                }
                None => return Err(here.err("E_PAREN", "missing ')' for this '('")),
                _ => items.push(self.node(depth)?),
            }
        }
    }

    fn node(&mut self, depth: usize) -> Result<Node<'s>> {
        let start = self.pos;
        let here = Span {
            start: start as u32,
            end: (start + 1) as u32,
        };
        self.count += 1;
        if depth > 64 || self.count > 250_000 {
            return Err(here.err("E_LIMIT", "maximum nesting 64 and maximum 250000 nodes"));
        }
        let form = match self.peek() {
            Some(b'(') => {
                self.pos += 1;
                Form::List(self.list(depth + 1, here)?)
            }
            Some(b')') => return Err(here.err("E_PAREN", "unexpected ')'")),
            Some(b'"') => {
                self.pos += 1;
                loop {
                    let c = self
                        .peek()
                        .ok_or_else(|| here.err("E_STRING", "unterminated string"))?;
                    self.pos += 1;
                    if c == b'"' {
                        break;
                    }
                    if c == b'\\' && self.peek().is_some() {
                        self.pos += 1;
                    }
                }
                Form::Text(
                    json::string(&self.src[start..self.pos])
                        .map_err(|e| here.err("E_STRING", e.to_string()))?
                        .into(),
                )
            }
            Some(b'\'') => {
                let text = &self.src[start..];
                let n = character(text).ok_or_else(|| {
                    let what = "expected one ASCII character such as 'a', ' ' or '\\n'";
                    here.err("E_CHAR", what)
                })?;
                self.pos += n.1;
                Form::Atom(&text[..n.1])
            }
            _ => {
                while let Some(c) = self.peek() {
                    if c.is_ascii_whitespace() || b"();\"".contains(&c) {
                        break;
                    }
                    self.pos += 1;
                }
                Form::Atom(&self.src[start..self.pos])
            }
        };
        Ok(Node {
            form,
            span: Span {
                start: start as u32,
                end: self.pos as u32,
            },
        })
    }
}

/// The forms of a program: types, modules and libraries first, then functions
/// and tests, then statements. Each keeps its place in the source.
pub fn parse(src: &str) -> Result<Vec<Node<'_>>> {
    let mut nodes = forms(src)?;
    let rank = |n: &Node| match n.call() {
        Ok(("struct" | "enum" | "result" | "import" | "extern", _)) => 0,
        Ok(("fn" | "test", _)) => 1,
        _ => 2,
    };
    crate::memory::sort_by(&mut nodes, |a, b| rank(a).cmp(&rank(b)));
    Ok(nodes)
}

/// Where the nesting first disagrees with the layout: the end of a form that
/// is indented less than its parentheses say, or the other way round.
pub fn misfit(src: &str) -> Option<usize> {
    let (b, mut depth, mut i, mut line, mut last) = (src.as_bytes(), 0u32, 0, 0, 0);
    let mut fresh = true;
    while i < b.len() {
        match b[i] {
            b'\n' => (line, fresh) = (i + 1, true),
            b';' => {
                i += b[i..]
                    .iter()
                    .position(|c| *c == b'\n')
                    .unwrap_or(b.len() - i);
                continue;
            }
            c if c.is_ascii_whitespace() => (),
            c => {
                if fresh && last > 0 && (i == line) == (depth > 0) && (c == b'(' || depth == 0) {
                    return Some(last);
                }
                fresh = false;
                match c {
                    b'(' => depth += 1,
                    b')' => depth = depth.saturating_sub(1),
                    b'"' => {
                        i += 1;
                        while i < b.len() && b[i] != b'"' {
                            i += 1 + usize::from(b[i] == b'\\');
                        }
                    }
                    b'\'' => i += character(src.get(i..)?).map_or(0, |(_, n)| n - 1),
                    _ => (),
                }
                last = i + 1;
            }
        }
        i += 1;
    }
    None
}

/// The forms in source order.
pub fn forms(src: &str) -> Result<Vec<Node<'_>>> {
    if src.len() > 4 * 1024 * 1024 {
        return Err(Span::default().err("E_LIMIT", "file exceeds 4 MiB"));
    }
    let mut p = Parser {
        src,
        pos: if src.starts_with('\u{feff}') { 3 } else { 0 },
        count: 0,
    };
    let mut nodes = Vec::new();
    p.skip();
    while p.peek().is_some() {
        nodes.push(p.node(0).map_err(|mut e| {
            if e.code == "E_PAREN"
                && let Some(at) = misfit(src)
            {
                let line = src[..at].matches('\n').count() + 1;
                e.message.push_str(&match e.message.starts_with("missing") {
                    true => format!(", by the layout at the end of line {line}"),
                    false => format!(", by the layout line {line} has one too many"),
                });
            }
            e
        })?);
        p.skip();
    }
    Ok(nodes)
}
