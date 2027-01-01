//! Lists grow at their end and never move. Everything else treats them as
//! buffers of their current length.
use super::*;
use crate::ir;

impl<'a> Lower<'a> {
    /// A positive constant size.
    pub(super) fn size(&self, n: &Node, what: &str) -> Result<u64> {
        let v = n.atom().ok().and_then(int_literal);
        v.filter(|v| *v > 0 && *v < 1 << 63)
            .map(|v| v as u64)
            .ok_or_else(|| {
                let text = format!("{what} needs a positive constant");
                n.span.err("E_LENGTH", text)
            })
    }

    pub(super) fn list(&mut self, args: &'a [Node<'a>], span: Span) -> Result<()> {
        let (id, t, limit) = match args {
            [id, t] => (id, t, None),
            [id, t, limit] => (id, t, Some(limit)),
            _ => return Err(span.err("E_ARITY", "use (list name type [limit])")),
        };
        let ty = self.records.stored(t)?;
        let size = self.records.layout(ty).1;
        let bytes = match limit {
            Some(n) => {
                let bytes = self.size(n, "a list limit")?.checked_mul(size);
                let Some(bytes) = bytes.filter(|b| *b <= ir::LARGEST) else {
                    return Err(n.span.err("E_LENGTH", "a list can hold at most 1 TiB"));
                };
                Some(bytes)
            }
            None => None,
        };
        self.modern("lists");
        self.body.lists.push(bytes);
        self.storage(U64, 2, false, span)?;
        self.bind(id, Local::List(Origin::Site(id.span.start), ty))
    }

    /// The list that an operation changes.
    pub(super) fn listed(&self, n: &Node) -> Result<(Origin, Ty)> {
        match self.lookup(n.name()?) {
            Some(Local::List(root, _)) if matches!(&self.input, Input::Borrowed(r) if r == root) => {
                Err(n.span.err("E_ALIAS", "input buffer is borrowed by for_u64"))
            }
            Some(Local::List(root, ty)) => Ok((*root, *ty)),
            _ => Err(n.span.err("E_BUFFER", "expected the name of a list")),
        }
    }

    pub(super) fn resizing(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Value> {
        let usage = match op {
            "push" => "(push list value)",
            "resize" => "(resize list length)",
            "append" => "(append list item...)",
            "pop" => "(pop list)",
            _ => "(clear list)",
        };
        let bad = || span.err("E_ARITY", format!("use {usage}"));
        let [xs, rest @ ..] = args else {
            return Err(bad());
        };
        let (root, ty) = self.listed(xs)?;
        match (op, rest) {
            ("push", [x]) => {
                self.typed(x, ty)?;
                return Ok(Value::new(U64, ""));
            }
            ("pop", []) => return Ok(Value::new(ty, "")),
            ("clear", []) => {}
            ("resize", [n]) => {
                self.typed(n, U64)?;
            }
            ("append", [_, ..]) => {
                let views: Vec<_> = if ty == Ty::U(8) {
                    let pairs = self.items(rest)?.into_iter().zip(rest);
                    // Numbers need room for their text.
                    self.storage(Ty::U(8), ir::SHOWN, false, span)?;
                    pairs
                        .filter_map(|(item, x)| match item {
                            text::Item::Bytes(b) => Some((b, x)),
                            _ => None,
                        })
                        .collect()
                } else {
                    let mut views = Vec::new();
                    for x in rest {
                        if !self.is_view(x) {
                            let text = "append takes buffers here, use push for one element";
                            return Err(x.span.err("E_TYPE", text));
                        }
                        let b = self.buffer(x, false)?;
                        b.ty.expect(ty, x.span)?;
                        views.push((b, x));
                    }
                    views
                };
                if let Some((_, x)) = views.iter().find(|v| v.0.root == root) {
                    let text = "a list cannot be appended to itself";
                    return Err(x.span.err("E_ALIAS", text));
                }
            }
            _ => return Err(bad()),
        }
        Ok(Value::unit())
    }

    /// Note a feature that the C route does not have.
    pub(super) fn modern(&mut self, what: &'static str) {
        self.body.modern.get_or_insert(what);
    }
}
