//! The plain surface: a reader for the indented notation that looks like
//! Python. It yields the same tree as the prefix reader, with these heads:
//! `=` targets value, `call` f args, `.` value name, `index`, `slice`, `do`.
//! `ir/build/plain.rs` gives the tree its types and its meaning.
use crate::syntax::{Error, Form, Node, Result, Span};

/// Whether a source is in the plain form. Prefix programs begin with a
/// parenthesis, and only their comments begin with a semicolon.
pub fn is(src: &str) -> bool {
    let text = src.trim_start_matches('\u{feff}').trim_start();
    !text.is_empty() && !text.starts_with(['(', ';'])
}

const KEYWORDS: &[&str] = &[
    "and", "as", "assert", "break", "class", "continue", "def", "del", "elif", "else", "except",
    "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "nonlocal", "not",
    "or", "pass", "raise", "return", "try", "while", "with", "yield",
];

/// Binary operators by rising strength. Longer names come first.
const BINARY: &[&[&str]] = &[
    &["|"],
    &["^"],
    &["&"],
    &["<<", ">>"],
    &["+", "-"],
    &["*", "//", "/", "%", "@"],
];

struct Reader<'s> {
    src: &'s str,
    pos: usize,
    /// Where the readable text ends. A part of an f-string ends early.
    end: usize,
    /// Open brackets. Line ends do not matter inside them.
    open: usize,
    depth: usize,
    count: usize,
}

pub fn parse(src: &str) -> Result<Vec<Node<'_>>> {
    if src.len() > 4 * 1024 * 1024 {
        return Err(Span::default().err("E_LIMIT", "file exceeds 4 MiB"));
    }
    let mut r = Reader {
        src,
        pos: if src.starts_with('\u{feff}') { 3 } else { 0 },
        end: src.len(),
        open: 0,
        depth: 0,
        count: 0,
    };
    let Some(first) = r.line()? else {
        return Ok(Vec::new());
    };
    let body = r.block(first)?;
    match r.line()? {
        Some(_) => Err(r.error("unexpected indentation")),
        None if tall(&body) => {
            Err(Span::default().err("E_LIMIT", "the program nests too deep, split it"))
        }
        None => Ok(body),
    }
}

/// Whether the tree is too high for the recursion of later passes. Operators
/// in a row nest as well.
fn tall(nodes: &[Node]) -> bool {
    let mut todo: Vec<_> = nodes.iter().map(|n| (n, 0)).collect();
    while let Some((n, depth)) = todo.pop() {
        if depth > 256 {
            return true;
        }
        if let Form::List(items) = &n.form {
            todo.extend(items.iter().map(|n| (n, depth + 1)));
        }
    }
    false
}

impl<'s> Reader<'s> {
    fn span(&self, start: usize) -> Span {
        Span {
            start: start as u32,
            end: self.pos.max(start + 1) as u32,
        }
    }
    fn error(&self, text: impl Into<String>) -> Error {
        self.span(self.pos).err("E_SYNTAX", text)
    }
    fn node(&mut self, start: usize, form: Form<'s>) -> Node<'s> {
        self.count += 1;
        Node {
            span: self.span(start),
            form,
        }
    }
    fn atom(&mut self, start: usize, text: &'s str) -> Node<'s> {
        self.node(start, Form::Atom(text))
    }
    fn form(&mut self, start: usize, head: &'s str, items: Vec<Node<'s>>) -> Node<'s> {
        let mut all = Vec::with_capacity(items.len() + 1);
        all.push(self.atom(start, head));
        all.extend(items);
        self.node(start, Form::List(all.into()))
    }
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.depth += 1;
        if self.depth > 64 || self.count > 250_000 {
            let text = "maximum nesting 64 and maximum 250000 nodes";
            return Err(self.span(self.pos).err("E_LIMIT", text));
        }
        let v = f(self);
        self.depth -= 1;
        v
    }

    fn rest(&self) -> &'s str {
        &self.src[self.pos..self.end]
    }
    fn peek(&self) -> u8 {
        self.rest().as_bytes().first().copied().unwrap_or(0)
    }
    /// Skip spaces and comments, and line ends inside brackets.
    fn skip(&mut self) {
        loop {
            match self.peek() {
                b' ' | b'\t' | b'\r' | 0x0c => self.pos += 1,
                b'\n' if self.open > 0 => self.pos += 1,
                b'\\' if self.rest().starts_with("\\\n") => self.pos += 2,
                b'\\' if self.rest().starts_with("\\\r\n") => self.pos += 3,
                b'#' => self.pos += self.rest().find('\n').unwrap_or(self.rest().len()),
                _ => break,
            }
        }
    }
    /// The indentation of the next line that is not empty.
    fn line(&mut self) -> Result<Option<usize>> {
        loop {
            let mut width = 0;
            let text = self.rest();
            let body = text.trim_start_matches([' ', '\t', '\r', '\x0c']);
            for c in text[..text.len() - body.len()].bytes() {
                width = match c {
                    b'\t' => width / 8 * 8 + 8,
                    b' ' => width + 1,
                    _ => width,
                };
            }
            if body.is_empty() {
                self.pos = self.end;
                return Ok(None);
            }
            if !body.starts_with(['#', '\n']) {
                return Ok(Some(width));
            }
            self.pos += text.len() - body.len();
            self.pos += body.find('\n').map_or(body.len(), |n| n + 1);
        }
    }

    fn word(&self) -> &'s str {
        let text = self.rest();
        let own = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let n = text.find(|c| !own(c)).unwrap_or(text.len());
        if text.starts_with(|c: char| c.is_ascii_digit()) {
            return "";
        }
        &text[..n]
    }
    /// Take a keyword or a symbol when it comes next.
    fn take(&mut self, what: &str) -> bool {
        self.skip();
        let found = if what.as_bytes()[0].is_ascii_alphabetic() {
            self.word() == what
        } else {
            self.rest().starts_with(what)
        };
        if found {
            self.pos += what.len();
        }
        found
    }
    fn need(&mut self, what: &str) -> Result<()> {
        if self.take(what) {
            return Ok(());
        }
        Err(self.error(format!("expected '{what}'")))
    }
    fn name(&mut self) -> Result<Node<'s>> {
        self.skip();
        let (start, text) = (self.pos, self.word());
        if text.is_empty() || KEYWORDS.contains(&text) {
            return Err(self.error("expected a name"));
        }
        self.pos += text.len();
        Ok(self.atom(start, text))
    }
    fn close(&mut self, end: &str) -> Result<()> {
        self.need(end)?;
        self.open -= 1;
        Ok(())
    }

    // Statements.
    fn block(&mut self, width: usize) -> Result<Vec<Node<'s>>> {
        let mut out = Vec::new();
        loop {
            self.statement(width, &mut out)?;
            let at = self.pos;
            match self.line()? {
                Some(w) if w == width => {}
                Some(w) if w > width => return Err(self.error("unexpected indentation")),
                _ => {
                    self.pos = at;
                    return Ok(out);
                }
            }
        }
    }
    /// The statements after a colon, on the same line or in a block.
    fn suite(&mut self, width: usize) -> Result<Node<'s>> {
        self.need(":")?;
        self.skip();
        let start = self.pos;
        let body = if self.peek() == b'\n' {
            self.pos += 1;
            match self.line()? {
                Some(w) if w > width => self.nested(|r| r.block(w))?,
                _ => return Err(self.error("expected an indented block")),
            }
        } else {
            let mut out = Vec::new();
            self.simple(&mut out)?;
            out
        };
        Ok(self.form(start, "do", body))
    }
    /// A word that continues a compound statement, such as else.
    fn follows(&mut self, width: usize, word: &str) -> Result<bool> {
        let at = self.pos;
        if self.line()? == Some(width) && self.take(word) {
            return Ok(true);
        }
        self.pos = at;
        Ok(false)
    }
    fn statement(&mut self, width: usize, out: &mut Vec<Node<'s>>) -> Result<()> {
        self.skip();
        let start = self.pos;
        if self.count > 250_000 {
            return Err(self.span(start).err("E_LIMIT", "maximum 250000 nodes"));
        }
        if self.peek() == b'@' {
            self.pos += 1;
            let what = self.expr()?;
            self.line_end()?;
            if self.line()? != Some(width) {
                return Err(self.error("expected a function after its decorator"));
            }
            let mut inner = Vec::new();
            self.statement(width, &mut inner)?;
            inner.insert(0, what);
            out.push(self.form(start, "decorate", inner));
            return Ok(());
        }
        let word = self.word();
        let node = match word {
            "if" => {
                self.pos += 2;
                self.branch(start, width)?
            }
            "while" => {
                self.pos += 5;
                let test = self.expr()?;
                let mut items = vec![test, self.suite(width)?];
                if self.follows(width, "else")? {
                    items.push(self.suite(width)?);
                }
                self.form(start, "while", items)
            }
            "for" => {
                self.pos += 3;
                let target = self.targets()?;
                self.need("in")?;
                let source = self.tuple()?;
                let mut items = vec![target, source, self.suite(width)?];
                if self.follows(width, "else")? {
                    items.push(self.suite(width)?);
                }
                self.form(start, "for", items)
            }
            "def" => {
                self.pos += 3;
                let name = self.name()?;
                self.need("(")?;
                self.open += 1;
                let params = self.params(")", true)?;
                self.close(")")?;
                let ret = if self.take("->") {
                    self.expr()?
                } else {
                    self.atom(start, "_")
                };
                let body = self.suite(width)?;
                self.form(start, "def", vec![name, params, ret, body])
            }
            "class" => {
                self.pos += 5;
                let name = self.name()?;
                let mut items = vec![name];
                if self.take("(") {
                    self.open += 1;
                    self.skip();
                    let at = self.pos;
                    let base = self.arguments()?;
                    items.push(self.form(at, "list", base));
                }
                items.push(self.suite(width)?);
                self.form(start, "class", items)
            }
            "try" => {
                self.pos += 3;
                let body = self.suite(width)?;
                let mut items = vec![body];
                while self.follows(width, "except")? {
                    let at = self.pos;
                    self.skip();
                    let kind = if self.peek() == b':' {
                        self.atom(at, "_")
                    } else {
                        self.expr()?
                    };
                    let name = if self.take("as") {
                        self.name()?
                    } else {
                        self.atom(at, "_")
                    };
                    let body = self.suite(width)?;
                    items.push(self.form(at, "except", vec![kind, name, body]));
                }
                for word in ["else", "finally"] {
                    if self.follows(width, word)? {
                        let at = self.pos;
                        let body = self.suite(width)?;
                        items.push(self.form(at, word_of(word), vec![body]));
                    }
                }
                if items.len() == 1 {
                    return Err(self.error("try needs except or finally"));
                }
                self.form(start, "try", items)
            }
            "with" | "yield" | "async" | "match" if word != "match" || self.matches() => {
                return Err(self
                    .span(start)
                    .err("E_PLAIN", format!("'{word}' is not supported")));
            }
            _ => return self.simple(out),
        };
        out.push(node);
        Ok(())
    }
    /// Whether the word match opens a statement and is not a variable.
    fn matches(&self) -> bool {
        let text = self.rest()["match".len()..].trim_start_matches(' ');
        let line = text.split('\n').next().unwrap_or_default();
        !text.starts_with(['=', '.', '[', ')', ',']) && line.trim_end().ends_with(':')
    }
    fn branch(&mut self, start: usize, width: usize) -> Result<Node<'s>> {
        let mut tests = vec![(start, self.expr()?, self.suite(width)?)];
        while self.follows(width, "elif")? {
            tests.push((self.pos, self.expr()?, self.suite(width)?));
        }
        let mut last = None;
        if self.follows(width, "else")? {
            last = Some(self.suite(width)?);
        }
        while let Some((at, test, body)) = tests.pop() {
            let mut items = vec![test, body];
            items.extend(last);
            let node = self.form(at, "if", items);
            if tests.is_empty() {
                return Ok(node);
            }
            last = Some(self.form(at, "do", vec![node]));
        }
        unreachable!()
    }
    /// Parameters as (name type default), with `_` for what is missing.
    fn params(&mut self, end: &str, typed: bool) -> Result<Node<'s>> {
        let start = self.pos;
        let mut out = Vec::new();
        loop {
            self.skip();
            if self.rest().starts_with(end) {
                return Ok(self.node(start, Form::List(out.into())));
            }
            let at = self.pos;
            if self.take("*") && self.take(",") || self.take("/") {
                self.take(",");
                continue;
            }
            if self.pos != at {
                return Err(self.error("a variable number of parameters is not supported"));
            }
            let name = self.name()?;
            let ty = if typed && self.take(":") {
                self.expr()?
            } else {
                self.atom(at, "_")
            };
            let default = if self.take("=") {
                self.expr()?
            } else {
                self.atom(at, "_")
            };
            out.push(self.node(at, Form::List(Box::new([name, ty, default]))));
            if !self.take(",") {
                self.skip();
                if !self.rest().starts_with(end) {
                    return Err(self.error(format!("expected ',' or '{end}'")));
                }
            }
        }
    }
    fn line_end(&mut self) -> Result<()> {
        self.skip();
        match self.peek() {
            b'\n' => self.pos += 1,
            0 if self.pos == self.end => {}
            _ => return Err(self.error("expected the end of the statement")),
        }
        Ok(())
    }
    /// Short statements up to the end of the line.
    fn simple(&mut self, out: &mut Vec<Node<'s>>) -> Result<()> {
        loop {
            let node = self.short()?;
            out.push(node);
            if !self.take(";") {
                break;
            }
            self.skip();
            if matches!(self.peek(), b'\n' | 0) {
                break;
            }
        }
        self.line_end()
    }
    fn ends(&mut self) -> bool {
        self.skip();
        matches!(self.peek(), b'\n' | b';' | 0)
    }
    fn short(&mut self) -> Result<Node<'s>> {
        self.skip();
        let (start, word) = (self.pos, self.word());
        match word {
            "pass" | "break" | "continue" => {
                self.pos += word.len();
                Ok(self.form(start, word, vec![]))
            }
            "return" | "raise" => {
                self.pos += word.len();
                let mut items = Vec::new();
                if !self.ends() {
                    items.push(self.tuple()?);
                    if word == "raise" && self.take("from") {
                        self.expr()?;
                    }
                }
                Ok(self.form(start, word, items))
            }
            "assert" => {
                self.pos += word.len();
                let mut items = vec![self.expr()?];
                if self.take(",") {
                    items.push(self.expr()?);
                }
                Ok(self.form(start, word, items))
            }
            "global" | "nonlocal" | "del" => {
                self.pos += word.len();
                let mut items = vec![self.postfix()?];
                while self.take(",") {
                    items.push(self.postfix()?);
                }
                Ok(self.form(start, word, items))
            }
            "import" | "from" => {
                self.pos += word.len();
                let text = self.rest();
                let n = text.find(['\n', ';', '#']).unwrap_or(text.len());
                let (from, n) = if text[..n].contains('(') {
                    (word, text.find(')').map_or(n, |n| n + 1))
                } else {
                    (word, n)
                };
                self.pos += n;
                let text = self.atom(start, text[..n].trim());
                Ok(self.form(start, from, vec![text]))
            }
            _ => self.assignment(start),
        }
    }
    fn assignment(&mut self, start: usize) -> Result<Node<'s>> {
        let first = self.tuple()?;
        self.skip();
        if self.peek() == b':' && self.open == 0 {
            self.pos += 1;
            let ty = self.expr()?;
            let mut items = vec![first, ty];
            if self.take("=") {
                items.push(self.tuple()?);
            }
            return Ok(self.form(start, "typed", items));
        }
        for op in [
            "+=", "-=", "**=", "*=", "//=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>=",
        ] {
            if self.take(op) {
                let at = self.pos;
                let value = self.tuple()?;
                let op = self.atom(at, &op[..op.len() - 1]);
                return Ok(self.form(start, "update", vec![op, first, value]));
            }
        }
        let mut items = vec![first];
        while !self.rest().starts_with("==") && self.take("=") {
            items.push(self.tuple()?);
        }
        if items.len() == 1 {
            return Ok(items.pop().unwrap());
        }
        Ok(self.form(start, "=", items))
    }

    // Expressions.
    /// One expression, or several with commas between them as a tuple.
    fn tuple(&mut self) -> Result<Node<'s>> {
        self.skip();
        let start = self.pos;
        let first = self.starred()?;
        if !self.take(",") {
            return Ok(first);
        }
        let mut items = vec![first];
        loop {
            self.skip();
            if matches!(self.peek(), b'\n' | b';' | b'=' | b')' | b']' | b':' | 0) {
                break;
            }
            items.push(self.starred()?);
            if !self.take(",") {
                break;
            }
        }
        Ok(self.form(start, "tuple", items))
    }
    fn starred(&mut self) -> Result<Node<'s>> {
        self.skip();
        let start = self.pos;
        if self.peek() == b'*' && !self.rest().starts_with("**") {
            self.pos += 1;
            let v = self.binary(0)?;
            return Ok(self.form(start, "*", vec![v]));
        }
        self.expr()
    }
    /// What a loop assigns to, up to the word in.
    fn targets(&mut self) -> Result<Node<'s>> {
        self.skip();
        let start = self.pos;
        let mut items = vec![self.postfix()?];
        let mut many = false;
        while self.take(",") {
            many = true;
            self.skip();
            if self.word() == "in" {
                break;
            }
            items.push(self.postfix()?);
        }
        Ok(if many {
            self.form(start, "tuple", items)
        } else {
            items.pop().unwrap()
        })
    }
    fn expr(&mut self) -> Result<Node<'s>> {
        self.nested(Self::ternary)
    }
    fn ternary(&mut self) -> Result<Node<'s>> {
        self.skip();
        let start = self.pos;
        if self.word() == "lambda" {
            self.pos += 6;
            let params = self.params(":", false)?;
            self.need(":")?;
            let body = self.expr()?;
            return Ok(self.form(start, "lambda", vec![params, body]));
        }
        let value = self.or()?;
        if self.take(":=") {
            let v = self.expr()?;
            return Ok(self.form(start, "walrus", vec![value, v]));
        }
        if !self.take("if") {
            return Ok(value);
        }
        let test = self.or()?;
        self.need("else")?;
        let other = self.expr()?;
        Ok(self.form(start, "choose", vec![test, value, other]))
    }
    fn or(&mut self) -> Result<Node<'s>> {
        self.chain("or", |r| r.chain("and", Self::not))
    }
    fn chain(
        &mut self,
        word: &'static str,
        next: impl Fn(&mut Self) -> Result<Node<'s>>,
    ) -> Result<Node<'s>> {
        self.skip();
        let start = self.pos;
        let first = next(self)?;
        if !self.take(word) {
            return Ok(first);
        }
        let mut items = vec![first, next(self)?];
        while self.take(word) {
            items.push(next(self)?);
        }
        Ok(self.form(start, word, items))
    }
    fn not(&mut self) -> Result<Node<'s>> {
        self.skip();
        let start = self.pos;
        if self.take("not") {
            let v = self.nested(Self::not)?;
            return Ok(self.form(start, "not", vec![v]));
        }
        let first = self.binary(0)?;
        let mut items = vec![first];
        loop {
            self.skip();
            let at = self.pos;
            let signs = ["==", "!=", "<=", ">=", "<", ">"];
            if self.rest().starts_with("<<") || self.rest().starts_with(">>") {
                break;
            }
            let op = if let Some(op) = signs.into_iter().find(|s| self.take(s)) {
                op
            } else if self.take("in") {
                "in"
            } else if self.take("is") {
                if self.take("not") { "is_not" } else { "is" }
            } else if self.take("not") {
                self.need("in")?;
                "not_in"
            } else {
                break;
            };
            items.push(self.atom(at, op));
            items.push(self.binary(0)?);
        }
        Ok(match items.len() {
            1 => items.pop().unwrap(),
            3 => {
                let right = items.pop().unwrap();
                let (op, left) = (items.pop().unwrap(), items.pop().unwrap());
                let items = Box::new([op, left, right]);
                self.node(start, Form::List(items))
            }
            _ => self.form(start, "compare", items),
        })
    }
    fn binary(&mut self, level: usize) -> Result<Node<'s>> {
        let Some(ops) = BINARY.get(level) else {
            return self.unary();
        };
        self.skip();
        let start = self.pos;
        let mut left = self.binary(level + 1)?;
        for _ in 0..200 {
            self.skip();
            let text = self.rest();
            let found = ops.iter().find(|op| {
                // Neither an update such as += nor a longer operator.
                text.strip_prefix(**op).is_some_and(|more| {
                    !more.starts_with('=') && !(**op == "*" && more.starts_with('*'))
                })
            });
            let Some(op) = found else { return Ok(left) };
            if *op == "/" && text.starts_with("//") || text.starts_with("//=") {
                return Ok(left);
            }
            self.pos += op.len();
            let right = self.binary(level + 1)?;
            left = self.form(start, op, vec![left, right]);
        }
        let text = "more than 200 operators in a row";
        Err(self.span(start).err("E_LIMIT", text))
    }
    fn unary(&mut self) -> Result<Node<'s>> {
        self.skip();
        let start = self.pos;
        for (sign, head) in [("-", "neg"), ("+", "pos"), ("~", "~")] {
            if self.take(sign) {
                let v = self.nested(Self::unary)?;
                return Ok(self.form(start, head, vec![v]));
            }
        }
        let base = self.postfix()?;
        self.skip();
        if self.rest().starts_with("**") && !self.rest().starts_with("**=") {
            self.pos += 2;
            let power = self.nested(Self::unary)?;
            return Ok(self.form(start, "**", vec![base, power]));
        }
        Ok(base)
    }
    fn postfix(&mut self) -> Result<Node<'s>> {
        self.skip();
        let start = self.pos;
        let mut v = self.primary()?;
        for _ in 0..200 {
            self.skip();
            match self.peek() {
                b'(' => {
                    self.pos += 1;
                    self.open += 1;
                    let mut items = vec![v];
                    items.extend(self.arguments()?);
                    v = self.form(start, "call", items);
                }
                b'[' => {
                    self.pos += 1;
                    self.open += 1;
                    v = self.subscript(start, v)?;
                }
                b'.' => {
                    self.pos += 1;
                    let name = self.name()?;
                    v = self.form(start, ".", vec![v, name]);
                }
                _ => return Ok(v),
            }
        }
        Err(self
            .span(start)
            .err("E_LIMIT", "more than 200 calls in a row"))
    }
    fn arguments(&mut self) -> Result<Vec<Node<'s>>> {
        let mut out = Vec::new();
        loop {
            if self.take(")") {
                self.open -= 1;
                return Ok(out);
            }
            let at = self.pos;
            let word = self.word();
            let after = self.rest()[word.len()..].trim_start_matches(' ');
            if !word.is_empty() && after.starts_with('=') && !after.starts_with("==") {
                let name = self.name()?;
                self.need("=")?;
                let value = self.expr()?;
                out.push(self.form(at, "named", vec![name, value]));
            } else {
                let v = self.starred()?;
                self.skip();
                let v = if self.word() == "for" {
                    self.clauses(at, "gen", vec![v])?
                } else {
                    v
                };
                out.push(v);
            }
            if !self.take(",") {
                self.close(")")?;
                return Ok(out);
            }
        }
    }
    fn subscript(&mut self, start: usize, v: Node<'s>) -> Result<Node<'s>> {
        let mut parts = Vec::new();
        loop {
            self.skip();
            let at = self.pos;
            if matches!(self.peek(), b':' | b']') {
                parts.push(self.atom(at, "_"));
            } else {
                let v = if parts.is_empty() {
                    self.tuple()?
                } else {
                    self.expr()?
                };
                parts.push(v);
            }
            if !self.take(":") {
                break;
            }
        }
        self.close("]")?;
        let head = if parts.len() == 1 { "index" } else { "slice" };
        if parts.len() > 3
            || head == "index" && parts[0].is("_") && self.src[..self.pos].ends_with("[]")
        {
            return Err(self.error("expected an index or a slice"));
        }
        parts.insert(0, v);
        Ok(self.form(start, head, parts))
    }
    /// The loops and conditions of a comprehension, after its value.
    fn clauses(
        &mut self,
        start: usize,
        head: &'s str,
        mut items: Vec<Node<'s>>,
    ) -> Result<Node<'s>> {
        loop {
            self.skip();
            let at = self.pos;
            if self.take("for") {
                let target = self.targets()?;
                self.need("in")?;
                let source = self.or()?;
                items.push(self.form(at, "for", vec![target, source]));
            } else if self.take("if") {
                let test = self.or()?;
                items.push(self.form(at, "if", vec![test]));
            } else {
                return Ok(self.form(start, head, items));
            }
        }
    }
    fn primary(&mut self) -> Result<Node<'s>> {
        self.skip();
        let start = self.pos;
        let c = self.peek();
        if c.is_ascii_digit()
            || c == b'.' && self.rest()[1..].starts_with(|c: char| c.is_ascii_digit())
        {
            return self.number(start);
        }
        let word = self.word();
        let quote = self.rest()[word.len()..].starts_with(['"', '\'']);
        if matches!(c, b'"' | b'\'') || quote && word.len() <= 2 {
            return self.strings(start);
        }
        if !word.is_empty() {
            return self.name();
        }
        let (end, head) = match c {
            b'(' => (")", "tuple"),
            b'[' => ("]", "list"),
            b'{' => ("}", "set"),
            _ => return Err(self.error("expected a value")),
        };
        self.pos += 1;
        self.open += 1;
        let (mut items, mut head, mut comma) = (Vec::new(), head, false);
        loop {
            self.skip();
            if self.rest().starts_with(end) {
                break;
            }
            let at = self.pos;
            let mut v = self.starred()?;
            if end == "}" && (items.is_empty() || head == "dict") {
                if self.take(":") {
                    head = "dict";
                    let value = self.expr()?;
                    v = self.node(at, Form::List(Box::new([v, value])));
                }
            }
            self.skip();
            if items.is_empty() && self.word() == "for" {
                let head = match head {
                    "tuple" => "gen",
                    "list" => "listcomp",
                    "set" => "setcomp",
                    _ => "dictcomp",
                };
                let v = self.clauses(start, head, vec![v])?;
                self.close(end)?;
                return Ok(v);
            }
            items.push(v);
            comma = self.take(",");
            if !comma {
                break;
            }
        }
        self.close(end)?;
        if head == "tuple" && items.len() == 1 && !comma {
            return Ok(items.pop().unwrap());
        }
        if end == "}" && items.is_empty() {
            head = "dict";
        }
        Ok(self.form(start, head, items))
    }
    fn number(&mut self, start: usize) -> Result<Node<'s>> {
        let text = self.rest().as_bytes();
        let radix = text.len() > 1 && text[0] == b'0' && b"xXoObB".contains(&text[1]);
        let mut n = 0;
        while let Some(c) = text.get(n) {
            let sign = matches!(c, b'+' | b'-') && !radix && matches!(text[n - 1], b'e' | b'E');
            if !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.') || sign) {
                break;
            }
            n += 1;
        }
        let text = &self.rest()[..n];
        self.pos += n;
        Ok(self.atom(start, text))
    }
    /// Neighboring string literals, which form one text.
    fn strings(&mut self, start: usize) -> Result<Node<'s>> {
        let (mut parts, mut text) = (Vec::new(), String::new());
        let (mut bytes, mut formatted) = (false, false);
        loop {
            self.skip();
            let word = self.word();
            let quoted = self.rest()[word.len()..].starts_with(['"', '\'']);
            if !quoted || word.len() > 2 {
                break;
            }
            let mode = word.to_ascii_lowercase();
            self.pos += word.len();
            let (raw, f) = (mode.contains('r'), mode.contains('f'));
            bytes |= mode.contains('b');
            formatted |= f;
            let q = self.rest().as_bytes()[0] as char;
            let long: String = std::iter::repeat_n(q, 3).collect();
            let close = if self.rest().starts_with(&long) {
                long
            } else {
                q.to_string()
            };
            let open = self.pos;
            self.pos += close.len();
            self.text(
                &close,
                raw,
                f,
                mode.contains('b'),
                open,
                &mut text,
                &mut parts,
            )?;
            self.pos += close.len();
        }
        if formatted {
            let last = self.node(start, Form::Text(text.into()));
            parts.push(last);
            return Ok(self.form(start, "fstring", parts));
        }
        let text = self.node(start, Form::Text(text.into()));
        Ok(if bytes {
            self.form(start, "bytes", vec![text])
        } else {
            text
        })
    }
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        close: &str,
        raw: bool,
        formatted: bool,
        bytes: bool,
        open: usize,
        text: &mut String,
        parts: &mut Vec<Node<'s>>,
    ) -> Result<()> {
        loop {
            let rest = self.rest();
            if rest.starts_with(close) {
                return Ok(());
            }
            let Some(c) = rest
                .chars()
                .next()
                .filter(|c| *c != '\n' || close.len() == 3)
            else {
                return Err(self.span(open).err("E_STRING", "unterminated string"));
            };
            if formatted && (rest.starts_with("{{") || rest.starts_with("}}")) {
                text.push(c);
                self.pos += 2;
            } else if formatted && c == '{' {
                let at = self.pos;
                let before = self.node(at, Form::Text(std::mem::take(text).into()));
                parts.push(before);
                let part = self.nested(|r| r.replacement(close))?;
                parts.push(part);
            } else if c == '\\' && !raw {
                self.pos += 1;
                self.escape(text, bytes)?;
            } else if c == '\\' {
                // A raw text keeps the backslash and what it protects.
                let next = rest[1..].chars().next().unwrap_or(' ');
                text.extend([c, next]);
                self.pos += 1 + next.len_utf8();
            } else {
                if c != '\r' || !rest.starts_with("\r\n") {
                    text.push(c);
                }
                self.pos += c.len_utf8();
            }
        }
    }
    /// `{value!r:spec}` as (format value conversion spec).
    fn replacement(&mut self, close: &str) -> Result<Node<'s>> {
        let start = self.pos;
        self.pos += 1;
        self.open += 1;
        let from = self.pos;
        let value = self.tuple()?;
        self.skip();
        let mut lead = None;
        if self.peek() == b'=' {
            self.pos += 1;
            lead = Some(&self.src[from..self.pos]);
        }
        let mut kind = if lead.is_some() { "r" } else { "_" };
        if self.take("!") {
            kind = self.word();
            self.pos += kind.len();
        }
        self.skip();
        self.open -= 1;
        let mut spec = Vec::new();
        if self.peek() == b':' {
            self.pos += 1;
            if lead.is_some() {
                kind = "_";
            }
            loop {
                let c = self.peek();
                if c == b'}' {
                    break;
                }
                if c == b'{' {
                    let part = self.nested(|r| r.replacement(close))?;
                    spec.push(part);
                    continue;
                }
                let n = self.rest().chars().next().map_or(0, char::len_utf8);
                if n == 0 || self.rest().starts_with(close) {
                    return Err(self.error("expected '}'"));
                }
                let (at, text) = (self.pos, &self.rest()[..n]);
                self.pos += n;
                spec.push(self.node(at, Form::Text(text.into())));
            }
        }
        if self.peek() != b'}' {
            return Err(self.error("expected '}'"));
        }
        self.pos += 1;
        let lead = self.node(start, Form::Text(lead.unwrap_or_default().into()));
        let kind = self.atom(start, kind);
        let spec = self.form(start, "spec", spec);
        Ok(self.form(start, "format", vec![value, kind, spec, lead]))
    }
    fn escape(&mut self, text: &mut String, bytes: bool) -> Result<()> {
        let rest = self.rest();
        let c = rest.chars().next().unwrap_or(' ');
        self.pos += c.len_utf8();
        let mut code = |r: &mut Self, from: usize, n: usize, radix: u32| {
            let v = rest.get(from..from + n);
            let v = v.and_then(|t| u32::from_str_radix(t, radix).ok());
            let v = v
                .and_then(char::from_u32)
                .ok_or_else(|| r.error("invalid escape"))?;
            r.pos += from + n - 1;
            text.push(v);
            Ok(())
        };
        match c {
            'x' => return code(self, 1, 2, 16),
            'u' if !bytes => return code(self, 1, 4, 16),
            'U' if !bytes => return code(self, 1, 8, 16),
            '0'..='7' => {
                let n = rest
                    .bytes()
                    .take(3)
                    .take_while(|c| (b'0'..b'8').contains(c));
                let n = n.count();
                return code(self, 0, n, 8);
            }
            _ => {}
        }
        match c {
            '\n' => {}
            '\r' => self.pos += usize::from(self.peek() == b'\n'),
            'n' => text.push('\n'),
            't' => text.push('\t'),
            'r' => text.push('\r'),
            'a' => text.push('\x07'),
            'b' => text.push('\x08'),
            'f' => text.push('\x0c'),
            'v' => text.push('\x0b'),
            '\\' | '\'' | '"' => text.push(c),
            _ => text.extend(['\\', c]),
        }
        Ok(())
    }
}

fn word_of(word: &str) -> &'static str {
    if word == "else" { "else" } else { "finally" }
}
