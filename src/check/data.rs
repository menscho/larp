//! Buffers and their views, lists, dicts, records, and what loops over them.
use super::*;

impl<'a> Check<'a> {
    pub(super) fn buffer(&mut self, node: &'a Node<'a>, write: bool) -> Result<Buffer> {
        let fixed = |text: &str| match write {
            true => Err(node.span.err("E_READONLY", text)),
            false => Ok(()),
        };
        let site = Origin::Site(node.span.start);
        let id = match &node.form {
            Form::Text(s) => {
                fixed("immutable text")?;
                return Ok(Buffer {
                    known: Some(s.len() as u64),
                    ..Buffer::view(site)
                });
            }
            Form::Atom(_) => node.name()?,
            Form::List(_) => {
                return match node.call()? {
                    ("slice", [source, first, end]) => {
                        let b = self.buffer(source, write)?;
                        self.typed(first, U64)?;
                        self.typed(end, U64)?;
                        let constant = |n: &Node| n.atom().ok().and_then(int_literal);
                        let known = match (constant(first), constant(end)) {
                            (Some(a), Some(z)) => {
                                if a > z || b.known.is_some_and(|len| z > len as i128) {
                                    return Err(node.span.err("E_BOUNDS", "invalid slice range"));
                                }
                                Some((z - a) as u64)
                            }
                            _ => None,
                        };
                        Ok(Buffer { known, ..b })
                    }
                    ("arg", [i]) if !self.own("arg") => {
                        fixed("arguments are read-only")?;
                        self.body.effects |= ARGS;
                        self.typed(i, U64)?;
                        Ok(Buffer::view(site))
                    }
                    ("key", [d, i]) if !self.own("key") => {
                        fixed("keys are read-only")?;
                        let root = self.table(d)?;
                        self.typed(i, U64)?;
                        Ok(Buffer::view(root))
                    }
                    (op @ ("word" | "part"), args) if !self.own(op) => {
                        fixed("a part of a text is read-only")?;
                        self.cut(op, args, node.span)
                    }
                    (op, _) if op != "slice" && self.is_view(node) => {
                        fixed("a chosen text is read-only")?;
                        self.chosen(node)
                    }
                    _ => {
                        let text = "expected a name or (slice buffer start end)";
                        Err(node.span.err("E_BUFFER", text))
                    }
                };
            }
        };
        match self.lookup(id) {
            Some(Local::Buf(b)) => {
                if matches!(self.input, Input::Borrowed(root) if root == b.root) {
                    let text = "input buffer is borrowed by for_u64";
                    return Err(node.span.err("E_ALIAS", text));
                }
                if !b.writable {
                    fixed(&format!("cannot write to '{id}'"))?;
                }
                Ok(b)
            }
            Some(Local::List(..) | Local::Items(..)) => {
                if self.owned_list(node).is_some() {
                    return Err(node.span.err(
                        "E_TYPE",
                        "a list with shared objects cannot be used as a buffer",
                    ));
                }
                let (root, ty) = self.listed(node)?;
                Ok(Buffer {
                    root,
                    ty,
                    known: None,
                    writable: true,
                })
            }
            _ => {
                let text = format!("expected a buffer, found '{id}'");
                Err(node.span.err("E_BUFFER", text))
            }
        }
    }
    pub(super) fn bytes(&mut self, n: &'a Node<'a>, write: bool) -> Result<Buffer> {
        let b = self.buffer(n, write)?;
        b.ty.expect(Ty::U(8), n.span)?;
        Ok(b)
    }

    /// Whether a form denotes a buffer view rather than a value.
    pub(super) fn is_view(&self, n: &Node) -> bool {
        match n.call() {
            Ok(("slice", _)) => true,
            Ok((op @ ("arg" | "key" | "word" | "part"), _)) => !self.own(op),
            Ok((op @ ("if" | "cond" | "do"), _)) if !self.own(op) => {
                choices(n).is_some_and(|v| v.iter().any(|n| self.is_view(n)))
            }
            Ok(_) => false,
            Err(_) => match &n.form {
                Form::Atom(s) => {
                    matches!(
                        self.lookup(s),
                        Some(Local::Buf(_) | Local::List(..) | Local::Items(..))
                    )
                }
                Form::Text(_) => true,
                Form::List(_) => false,
            },
        }
    }

    /// A view that a condition selects. Only one choice can be a buffer, so
    /// that the result still stands for one buffer.
    fn chosen(&mut self, n: &'a Node<'a>) -> Result<Buffer> {
        let (op, args) = n.call()?;
        self.scopes.push(HashMap::default());
        match (op, args) {
            ("do", [keep, _]) => {
                self.declaration(keep, false)?;
            }
            ("if", [test, ..]) => {
                self.typed(test, Ty::Bool)?;
            }
            _ => {
                for clause in args {
                    let test = &clause.list()?[0];
                    if !test.is("else") {
                        self.typed(test, Ty::Bool)?;
                    }
                }
            }
        }
        let mut found: Option<(Buffer, bool)> = None;
        for x in choices(n).unwrap_or_default() {
            if self.leaves(x) {
                self.typed(x, Ty::Unit)?;
                continue;
            }
            if !self.is_view(x) {
                let text = "this choice must be a text or buffer like the other";
                return Err(x.span.err("E_TYPE", text));
            }
            let b = self.buffer(x, false)?;
            let fixed = matches!(x.form, Form::Text(_));
            if let Some((old, plain)) = found {
                b.ty.expect(old.ty, x.span)?;
                if !fixed && !plain && b.root != old.root {
                    let text = "the choices are different buffers, only one can be";
                    return Err(x.span.err("E_ALIAS", text));
                }
            }
            if found.is_none_or(|f| f.1) {
                found = Some((b, fixed));
            }
        }
        self.scopes.pop();
        let (b, _) = found.ok_or_else(|| n.span.err("E_BUFFER", "expected a buffer"))?;
        Ok(Buffer {
            known: None,
            writable: false,
            ..b
        })
    }

    /// (word TEXT I) or (part TEXT SEPARATOR I)
    fn cut(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Buffer> {
        let (source, separator, i) = match (op, args) {
            ("word", [source, i]) => (source, None, i),
            ("part", [source, s, i]) => (source, Some(s), i),
            ("word", _) => return Err(span.err("E_ARITY", "use (word text index)")),
            _ => return Err(span.err("E_ARITY", "use (part text separator index)")),
        };
        let root = self.bytes(source, false)?.root;
        if let Some(s) = separator {
            self.typed(s, Ty::U(8))?;
        }
        self.typed(i, U64)?;
        Ok(Buffer::view(root))
    }

    pub(super) fn as_dict(&self, n: &Node) -> Option<Origin> {
        match self.lookup(n.atom().ok()?)? {
            Local::Dict(root, _) => Some(root),
            _ => None,
        }
    }
    pub(super) fn valued(&self, n: &Node) -> Result<(Origin, Ty)> {
        match self.lookup(n.name()?) {
            Some(Local::Dict(root, Some(ty))) => Ok((root, ty)),
            _ => Err(n.span.err(
                "E_TYPE",
                "expected a dict with values, use (dict NAME TYPE)",
            )),
        }
    }
    pub(super) fn table(&self, n: &Node) -> Result<Origin> {
        let found = self.as_dict(n);
        found.ok_or_else(|| n.span.err("E_BUFFER", "expected the name of a dict"))
    }

    pub(super) fn dict(&mut self, args: &'a [Node<'a>], span: Span) -> Result<()> {
        let usage = || span.err("E_ARITY", "use (dict name [type] [keys [bytes]])");
        let (id, args) = args.split_first().ok_or_else(usage)?;
        let (value, sizes) = dict_args(args);
        if sizes.len() > 2 {
            return Err(usage());
        }
        let ty = value.map(|t| self.records.stored(t)).transpose()?;
        let size = |n: &Node| {
            let v = n.atom().ok().and_then(int_literal);
            let v = v.filter(|v| (1..=0x7fff_ffff).contains(v));
            let text = "a dict needs positive constant sizes";
            v.map(|v| v as u64)
                .ok_or_else(|| n.span.err("E_LENGTH", text))
        };
        let root = Origin::Site(id.span.start);
        if let [count, rest @ ..] = sizes {
            let keys = size(count)?;
            let bytes = rest.first().map_or(Ok(16 * keys), size)?;
            let values = ty.map_or(0, |t| self.records.layout(t).1 * keys);
            self.reserve(Ty::U(8), 8 * ir::dict(keys, bytes).0 + values, count.span)?;
        } else {
            self.body.tables += 1;
            if let Some(t) = ty {
                let bytes = ir::KEYS * self.records.layout(t).1;
                if bytes > ir::LARGEST {
                    return Err(span.err("E_LENGTH", "dict value is too large"));
                }
                self.body.lists.push(Some(bytes));
            }
        }
        self.bind(id, Local::Dict(root, ty))
    }
    /// Find a key, or add it. A full dict traps at the whole form.
    pub(super) fn slot(&mut self, d: &'a Node<'a>, key: &'a Node<'a>) -> Result<Ty> {
        self.table(d)?;
        let text = if self.is_view(key) {
            match self.buffer(key, false)?.ty {
                Ty::U(8) => return Ok(U64),
                ty => format!("a key is u8 text or an integer, not a buffer of {ty}"),
            }
        } else {
            self.body.activation += 16;
            match self.scalar(key, None)? {
                ty if ty.integer() => return Ok(U64),
                ty => format!("a key is u8 text or an integer, not {ty}"),
            }
        };
        Err(key.span.err("E_TYPE", text))
    }

    pub(super) fn list(&mut self, args: &'a [Node<'a>], span: Span) -> Result<()> {
        let (id, t, limit) = match args {
            [id, t] => (id, t, None),
            [id, t, limit] => (id, t, Some(limit)),
            _ => return Err(span.err("E_ARITY", "use (list name type [limit])")),
        };
        let ty = self.records.list_item(t)?;
        let size = self.records.layout(ty).1;
        let most = |n: &Node| {
            let v = n.atom().ok().and_then(int_literal);
            let v = v.filter(|v| *v > 0 && *v < 1 << 63).ok_or_else(|| {
                let text = "a list limit needs a positive constant";
                n.span.err("E_LENGTH", text)
            })?;
            let bytes = (v as u64).checked_mul(size).filter(|b| *b <= ir::LARGEST);
            bytes.ok_or_else(|| n.span.err("E_LENGTH", "a list can hold at most 1 TiB"))
        };
        let bytes = limit.map(most).transpose()?;
        if self.records.managed(ty) {
            let Some(bytes) = bytes else {
                return Err(t.span.err(
                    "E_TYPE",
                    "a list with shared objects needs an element limit",
                ));
            };
            let heap = self.records.owned(ty).saturating_mul(bytes / size);
            self.body.heap = self.body.heap.saturating_add(heap);
            // A later iteration can still find the object in this list.
            if matches!(ty, Ty::Shared(_)) {
                self.reassigned.insert(ty);
            }
        }
        self.body.lists.push(bytes);
        self.reserve(U64, 2, span)?;
        self.bind(id, Local::List(Origin::Site(id.span.start), ty))
    }
    pub(super) fn owned_list(&self, n: &Node) -> Option<(Origin, Ty)> {
        match self.lookup(n.atom().ok()?)? {
            Local::List(root, ty) if self.records.managed(ty) => Some((root, ty)),
            Local::Items(root, ty) => Some((root, ty)),
            _ => None,
        }
    }

    /// A borrowed slot stays initialized until the operation finishes.
    pub(super) fn elements(&mut self, n: &'a Node<'a>, write: bool) -> Result<Buffer> {
        let Some((root, ty)) = self.owned_list(n) else {
            return self.buffer(n, write);
        };
        if write {
            self.listed(n)?;
        }
        self.locked.push(root);
        Ok(Buffer {
            root,
            ty,
            known: None,
            writable: true,
        })
    }

    /// The list that an operation changes.
    pub(super) fn listed(&self, n: &Node) -> Result<(Origin, Ty)> {
        match self.lookup(n.name()?) {
            Some(Local::List(root, ty)) => {
                if self.locked.contains(&root) {
                    return Err(n.span.err(
                        "E_ALIAS",
                        "cannot change a list while its elements are borrowed",
                    ));
                }
                if matches!(self.input, Input::Borrowed(r) if r == root) {
                    let text = "input buffer is borrowed by for_u64";
                    return Err(n.span.err("E_ALIAS", text));
                }
                Ok((root, ty))
            }
            Some(Local::Items(..)) => {
                let text = format!("'{}' is a read-only list", n.name()?);
                Err(n.span.err("E_READONLY", text))
            }
            _ => Err(n.span.err("E_BUFFER", "expected the name of a list")),
        }
    }
    pub(super) fn resizing(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Ty> {
        let bad = || {
            let usage = match op {
                "push" => "(push list value)",
                "resize" => "(resize list length)",
                "append" => "(append list item...)",
                "pop" => "(pop list)",
                "release" => "(release list)",
                _ => "(clear list)",
            };
            span.err("E_ARITY", format!("use {usage}"))
        };
        let [xs, rest @ ..] = args else {
            return Err(bad());
        };
        let (root, ty) = self.listed(xs)?;
        match (op, rest) {
            ("push", [x]) => {
                self.typed(x, ty)?;
                return Ok(U64);
            }
            ("pop", []) => return Ok(ty),
            ("clear" | "release", []) => {}
            ("resize", [n]) => {
                if self.records.managed(ty) {
                    return Err(span.err(
                        "E_TYPE",
                        "shared objects have no zero value, use push or pop",
                    ));
                }
                self.typed(n, U64)?;
            }
            ("append", [_, ..]) => {
                let found = if ty == Ty::U(8) {
                    // Numbers need room for their text.
                    self.reserve(Ty::U(8), ir::SHOWN, span)?;
                    self.items(rest)?
                } else {
                    let mut found = Vec::new();
                    for x in rest {
                        if let Some((from, item)) = self.owned_list(x) {
                            item.expect(ty, x.span)?;
                            self.part(ty, self.items_of(x).is_some(), x)?;
                            found.push(Some(from));
                            continue;
                        }
                        if !self.is_view(x) {
                            let text = "append takes buffers here, use push for one element";
                            return Err(x.span.err("E_TYPE", text));
                        }
                        let b = self.buffer(x, false)?;
                        b.ty.expect(ty, x.span)?;
                        found.push(Some(b.root));
                    }
                    found
                };
                if let Some(i) = found.iter().position(|r| *r == Some(root)) {
                    let text = "a list cannot be appended to itself";
                    return Err(rest[i].span.err("E_ALIAS", text));
                }
            }
            _ => return Err(bad()),
        }
        Ok(Ty::Unit)
    }

    /// (sort BUFFER A B LESS) merges into memory of the same size and back.
    pub(super) fn arrange(
        &mut self,
        a: &'a Node<'a>,
        names: [&'a Node<'a>; 2],
        less: &'a Node<'a>,
    ) -> Result<()> {
        let b = self.buffer(a, true)?;
        match b.known {
            Some(n) => self.reserve(b.ty, n, a.span)?,
            None => self.body.lists.push(None),
        }
        self.scopes.push(HashMap::default());
        for id in names {
            self.bind(id, Local::Scalar(b.ty, false))?;
        }
        // This is no loop that break or continue could mean.
        let loops = std::mem::take(&mut self.loops);
        self.typed(less, Ty::Bool)?;
        self.loops = loops;
        self.scopes.pop();
        Ok(())
    }

    /// Programs cannot touch the fields of a module's type that start with an
    /// underscore, so they cannot forge a handle.
    fn visible(&self, of: Ty, field: &(String, Ty), span: Span) -> Result<()> {
        if field.0.starts_with('_') && self.records.imported(of) && self.outside() {
            let text = format!("field '{}' is internal to its module", field.0);
            return Err(span.err("E_FIELD", text));
        }
        Ok(())
    }
    pub(super) fn field(&self, of: Ty, key: &Node) -> Result<Ty> {
        let Some(Shape::Struct(fields)) = self.records.shape(of) else {
            return Err(key.span.err("E_TYPE", "only a struct has fields"));
        };
        let id = key.name()?;
        let found = fields.iter().find(|f| f.0 == id).ok_or_else(|| {
            let known: Vec<_> = fields.iter().map(|f| f.0.as_str()).collect();
            let known = known.join(", ");
            key.span
                .err("E_NAME", format!("unknown field '{id}', expected {known}"))
        })?;
        self.visible(of, found, key.span)?;
        Ok(found.1)
    }
    pub(super) fn record(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Ty> {
        let bad = || span.err("E_TYPE", format!("wrong type or arguments for '{op}'"));
        let types = self.records;
        let named = |n: &Node| -> Result<(Ty, &'a Shape)> {
            let ty = types.at(n)?;
            Ok((ty, types.shape(ty).ok_or_else(bad)?))
        };
        match (op, args) {
            ("new", [name, values @ ..]) => {
                let (ty, Shape::Struct(fields)) = named(name)? else {
                    return Err(bad());
                };
                if values.len() != fields.len() {
                    let known: Vec<_> = fields.iter().map(|f| format!("{} {}", f.0, f.1)).collect();
                    let known = known.join(", ");
                    let text = format!("expected {} values, one per field: {known}", fields.len());
                    return Err(span.err("E_ARITY", text));
                }
                for (i, (v, field)) in values.iter().zip(fields).enumerate() {
                    self.visible(ty, field, span)?;
                    self.typed(v, field.1)?;
                    if i + 1 < values.len() && types.managed(field.1) {
                        // Keep this value while later fields are evaluated.
                        self.hold(field.1);
                    }
                }
                Ok(ty)
            }
            ("field", [object, key]) => {
                let (of, look) = self.read(object)?;
                let ty = self.field(of.object().unwrap_or(of), key)?;
                self.part(ty, look, object)
            }
            ("variant", [name, key]) => {
                let (ty, Shape::Enum(tags)) = named(name)? else {
                    return Err(bad());
                };
                let id = key.name()?;
                if !tags.iter().any(|s| s == id) {
                    let known = tags.join(", ");
                    let text = format!("unknown variant '{id}', expected {known}");
                    return Err(key.span.err("E_NAME", text));
                }
                Ok(ty)
            }
            ("ok" | "err", [name, x]) => {
                let (ty, Shape::Result(inner)) = named(name)? else {
                    return Err(bad());
                };
                self.typed(x, if op == "ok" { *inner } else { U64 })?;
                Ok(ty)
            }
            ("is_ok" | "unwrap" | "error", [r]) => {
                let ty = self.scalar(r, None)?;
                let Some(Shape::Result(inner)) = types.shape(ty) else {
                    return Err(bad());
                };
                Ok(match op {
                    "is_ok" => Ty::Bool,
                    "unwrap" => *inner,
                    _ => U64,
                })
            }
            _ => Err(bad()),
        }
    }

    /// Open the scope of a loop whose item is a value.
    pub(super) fn each(&mut self, id: &'a Node<'a>, ty: Ty) -> Result<()> {
        self.scopes.push(HashMap::default());
        self.bind(id, Local::Scalar(ty, false))
    }
    /// The same for an element, which a read-only list does not give away.
    pub(super) fn item(&mut self, id: &'a Node<'a>, xs: &Node, ty: Ty) -> Result<()> {
        if self.items_of(xs).is_none() {
            return self.each(id, ty);
        }
        self.scopes.push(HashMap::default());
        self.bind(id, Local::Look(ty))
    }
    pub(super) fn range(
        &mut self,
        id: &'a Node<'a>,
        start: &'a Node<'a>,
        end: &'a Node<'a>,
    ) -> Result<()> {
        self.typed(start, U64)?;
        self.typed(end, U64)?;
        self.each(id, U64)
    }

    // User-defined functions keep their meaning in existing range bounds.
    pub(super) fn stream(&self, n: &Node) -> bool {
        matches!(&n.form, Form::List(v) if matches!(v.first().map(|n| &n.form),
             Some(Form::Atom(name @ ("ints" | "chunks" | "lines" | "words"))) if !self.own(name)))
    }
    /// Reserve the memory of an input loop. Returns what it binds.
    pub(super) fn open_stream(&mut self, source: &'a Node<'a>) -> Result<Local> {
        let span = source.span;
        if !matches!(self.input, Input::Free) {
            return Err(span.err("E_EFFECT", "cannot nest stdin scanners"));
        }
        let (op, mut args) = source.call()?;
        let mut item = U64;
        if op == "ints"
            && let [first, rest @ ..] = args
            && !first.atom().is_ok_and(is_literal)
        {
            (item, args) = (Ty::scalar(first)?, rest);
            if !item.integer() {
                let text = "ints reads integers, use words and parse for others";
                return Err(first.span.err("E_TYPE", text));
            }
        }
        let n = match args {
            [] if matches!(op, "ints" | "chunks") => 65536,
            [] => ir::LONGEST,
            [size] => int_literal(size.atom()?)
                .filter(|n| (1..=0x7fff_ffff).contains(n))
                .ok_or_else(|| {
                    let text = "expected a positive stream capacity";
                    size.span.err("E_LENGTH", text)
                })? as u64,
            _ => return Err(span.err("E_ARITY", "expected an optional stream capacity")),
        };
        self.reserve(Ty::U(8), ir::room(op, n), span)?;
        self.body.activation += ir::STATE;
        self.body.effects |= INPUT;
        self.input = Input::Stream;
        Ok(if op == "ints" {
            Local::Scalar(item, false)
        } else {
            Local::Buf(Buffer::view(Origin::Site(span.start)))
        })
    }

    pub(super) fn count(&mut self, args: &'a [Node<'a>], span: Span) -> Result<Ty> {
        let [id, source @ .., test] = args else {
            return Err(span.err("E_ARITY", "use (count x source predicate)"));
        };
        self.over(id, source, test, Some(Ty::Bool))?;
        Ok(U64)
    }
    pub(super) fn sum(&mut self, args: &'a [Node<'a>], span: Span) -> Result<Ty> {
        // The first item decides whether to add integers or floats.
        let (ty, last) = match args {
            [a] if self.stream(a) => {
                let ty = match self.open_stream(a)? {
                    Local::Scalar(ty, _) => ty,
                    _ => Ty::U(8),
                };
                self.input = Input::Free;
                (ty, a)
            }
            [a] => match self.buffer(a, false)?.ty {
                Ty::Named(_) => return Err(a.span.err("E_TYPE", "sum adds numbers")),
                Ty::Bool => (U64, a),
                ty => (ty, a),
            },
            [id, source @ .., expr] if source.len() <= 2 && !source.is_empty() => {
                (self.over(id, source, expr, None)?, expr)
            }
            _ => {
                return Err(span.err(
                    "E_ARITY",
                    "use (sum source), (sum x source expr) or (sum i start end expr)",
                ));
            }
        };
        match ty {
            Ty::F(_) => Ok(Ty::F(64)),
            Ty::I(_) => Ok(I64),
            Ty::U(_) => Ok(U64),
            _ => {
                let text = "sum adds numbers, use count for a condition";
                Err(last.span.err("E_TYPE", text))
            }
        }
    }
    /// The type of an expression for every item of a source or range.
    fn over(
        &mut self,
        id: &'a Node<'a>,
        source: &'a [Node<'a>],
        expr: &'a Node<'a>,
        want: Option<Ty>,
    ) -> Result<Ty> {
        let free = matches!(self.input, Input::Free);
        let locked = self.locked.len();
        match source {
            [start, end] => self.range(id, start, end)?,
            [source] if self.stream(source) => {
                let item = self.open_stream(source)?;
                self.scopes.push(HashMap::default());
                self.bind(id, item)?;
            }
            _ => {
                let ty = self.elements(&source[0], false)?.ty;
                self.item(id, &source[0], ty)?;
            }
        }
        self.loops += 1;
        let ty = match want {
            Some(ty) => self.typed(expr, ty)?,
            None => self.scalar(expr, None)?,
        };
        self.loops -= 1;
        self.scopes.pop();
        self.locked.truncate(locked);
        if free {
            self.input = Input::Free;
        }
        Ok(ty)
    }
}
