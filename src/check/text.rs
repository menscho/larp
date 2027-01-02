//! Printed lines, number parsing and the forms that choose between clauses.
use super::*;

impl<'a> Check<'a> {
    /// What print and append can show. Returns the buffer behind each item.
    pub(super) fn items(&mut self, args: &'a [Node<'a>]) -> Result<Vec<Option<Origin>>> {
        let mut found = Vec::new();
        for x in args {
            found.push(match x.call() {
                Ok(("fixed", [value, digits])) if !self.own("fixed") => {
                    if !self.scalar(value, None)?.float() {
                        let text = "fixed takes an f32 or f64 value";
                        return Err(value.span.err("E_TYPE", text));
                    }
                    let n = digits.atom().ok().and_then(int_literal);
                    if !n.is_some_and(|n| (0..=17).contains(&n)) {
                        let text = "expected 0 to 17 decimal places";
                        return Err(digits.span.err("E_LENGTH", text));
                    }
                    None
                }
                _ if self.is_view(x) => {
                    let b = self.buffer(x, false)?;
                    if b.ty != Ty::U(8) {
                        let text = format!("print shows u8 text, not a buffer of {}", b.ty);
                        return Err(x.span.err("E_TYPE", text));
                    }
                    Some(b.root)
                }
                _ => {
                    let ty = self.scalar(x, None)?;
                    if !self.records.compares(ty) {
                        let text = "print requires a scalar, enum or text";
                        return Err(x.span.err("E_TYPE", text));
                    }
                    None
                }
            });
        }
        Ok(found)
    }

    /// (parse RESULT view) returns a declared result. (parse SCALAR view)
    /// returns the value and traps on anything else.
    pub(super) fn parse(&mut self, t: &'a Node<'a>, view: &'a Node<'a>) -> Result<Ty> {
        let named = self.records.at(t)?;
        let ty = match self.records.shape(named) {
            Some(Shape::Result(inner)) => *inner,
            _ => named,
        };
        if !ty.numeric() {
            let text = "parse needs a number type or a result of one";
            return Err(t.span.err("E_TYPE", text));
        }
        self.bytes(view, false)?;
        Ok(named)
    }

    /// Every variant needs a clause if a match has no else.
    pub(super) fn covered(&mut self, x: &'a Node<'a>, cases: &[Node], span: Span) -> Result<()> {
        let ty = self.scalar(x, None)?;
        let all = match self.records.shape(ty) {
            Some(Shape::Enum(tags)) => tags.iter().map(String::as_str).collect(),
            _ if ty == Ty::Bool => vec!["true", "false"],
            _ => return Err(span.err("E_BRANCH", "a match on numbers needs an else clause")),
        };
        let missing = all.iter().filter(|s| !cases.iter().any(|c| c.is(s)));
        let missing: Vec<_> = missing.copied().collect();
        if !missing.is_empty() {
            let text = format!("no clause for {}", missing.join(", "));
            return Err(span.err("E_BRANCH", text));
        }
        Ok(())
    }

    /// Leave the current function. Static buffers need no cleanup.
    pub(super) fn leave(&mut self, args: &'a [Node<'a>], span: Span) -> Result<()> {
        if self.window.is_some() {
            return Err(span.err("E_LOOP", "return cannot leave a window action"));
        }
        let f = &self.functions[self.index];
        let ret = if f.script { Ty::Unit } else { f.ret };
        let usage = match args {
            [] if ret == Ty::Unit => return Ok(()),
            [x] if let Some(t) = self.local_box(x) => return t.expect(ret, x.span),
            [x] if ret != Ty::Unit => return self.typed(x, ret).map(drop),
            _ if ret == Ty::Unit => "use (return) in this function",
            _ => "use (return value) in this function",
        };
        Err(span.err("E_ARITY", usage))
    }

    /// Clauses run top to bottom. Each may hold several forms, like `do`.
    pub(super) fn cond(
        &mut self,
        clauses: &'a [Node<'a>],
        expected: Option<Ty>,
        span: Span,
    ) -> Result<Ty> {
        let usage = "use (cond (test body...) ... (else body...))";
        if clauses.is_empty() {
            return Err(span.err("E_ARITY", usage));
        }
        let mut ty = None;
        let quiet = expected == Some(Ty::Unit);
        for (i, clause) in clauses.iter().enumerate() {
            let [test, body @ .., last] = clause.list()? else {
                return Err(clause.span.err("E_ARITY", usage));
            };
            if !test.is("else") {
                self.typed(test, Ty::Bool)?;
            } else if i + 1 != clauses.len() {
                return Err(clause.span.err("E_BRANCH", "else must be the last clause"));
            }
            let all = &clause.list()?[1..];
            self.scopes.push(HashMap::default());
            if quiet && body.is_empty() && idle(last) {
            } else if self.leaves(last) {
                self.sequence(all, Some(Ty::Unit))?;
            } else {
                let found = self.sequence(all, ty.or(expected))?;
                found.expect(*ty.get_or_insert(found), last.span)?;
            }
            self.scopes.pop();
        }
        // Only literals: values that somebody forgot to use.
        let literal = |c: &Node| matches!(c.list(), Ok([_, x]) if idle(x));
        let ty = match ty {
            None if quiet && clauses.iter().all(literal) => U64,
            _ => ty.unwrap_or(Ty::Unit),
        };
        if ty != Ty::Unit && !closed(clauses) {
            return Err(span.err("E_BRANCH", "value-producing cond needs an else clause"));
        }
        Ok(ty)
    }
}
