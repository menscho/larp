//! Dicts map keys to dense positions. Values live in ordinary buffers.
use super::*;

impl<'a> Lower<'a> {
    pub(super) fn as_dict(&self, n: &Node) -> Option<(Origin, &str)> {
        match self.lookup(n.atom().ok()?)? {
            Local::Dict(root, name) => Some((*root, name)),
            _ => None,
        }
    }
    pub(super) fn table(&self, n: &Node) -> Result<(Origin, String)> {
        let found = self.as_dict(n).map(|(root, name)| (root, name.to_owned()));
        found.ok_or_else(|| n.span.err("E_BUFFER", "expected the name of a dict"))
    }

    pub(super) fn dict(
        &mut self,
        args: &'a [Node<'a>],
        span: Span,
        plan: Option<&mut Lifetimes>,
    ) -> Result<()> {
        if let [id] = args {
            self.modern("dicts that grow");
            self.body.tables += 1;
            return self.bind(id, Local::Dict(Origin::Site(id.span.start), String::new()));
        }
        let (id, count, rest) = match args {
            [id, count] => (id, count, None),
            [id, count, bytes] => (id, count, Some(bytes)),
            _ => return Err(span.err("E_ARITY", "use (dict name [keys [bytes]])")),
        };
        let size = |n: &Node| {
            let v = n.atom().ok().and_then(int_literal);
            v.filter(|v| (1..=0x7fff_ffff).contains(v))
                .map(|v| v as u64)
                .ok_or_else(|| {
                    n.span
                        .err("E_LENGTH", "a dict needs positive constant sizes")
                })
        };
        let keys = size(count)?;
        let bytes = rest.map_or(Ok(16 * keys), size)?;
        let (words, mask) = crate::ir::dict(keys, bytes);
        let slot = match plan {
            Some(p) => Some((id.name()?, p)),
            None => None,
        };
        let name = self.allocate(U64, words, 4 + mask.div_ceil(2), count.span, slot)?;
        self.body.dicts = true;
        self.line(format_args!(
            "l_dict({name}, {keys}ULL, {bytes}ULL, {mask}ULL);"
        ));
        self.bind(id, Local::Dict(Origin::Site(id.span.start), name))
    }

    /// Find a key, or add it. A full dict traps at the whole form.
    pub(super) fn slot(
        &mut self,
        d: &'a Node<'a>,
        key: &'a Node<'a>,
        add: bool,
        span: Span,
    ) -> Result<Value> {
        let (_, d) = self.table(d)?;
        let (p, n) = if self.is_view(key) {
            let b = self.buffer(key, false)?;
            if b.ty != Ty::U(8) {
                let text = format!("a key is u8 text or an integer, not a buffer of {}", b.ty);
                return Err(key.span.err("E_TYPE", text));
            }
            (b.name, b.len)
        } else {
            let v = self.scalar(key, None)?;
            if !v.ty.integer() {
                let text = format!("a key is u8 text or an integer, not {}", v.ty);
                return Err(key.span.err("E_TYPE", text));
            }
            self.body.activation += 16;
            let whole = self.eval(U64, format_args!("(uint64_t){}", v.code)).code;
            (
                self.code(format_args!("(const uint8_t *)&{whole}")),
                self.code("8"),
            )
        };
        let add = u8::from(add);
        let at = self.eval(U64, format_args!("l_slot({d}, {p}, {n}, {add})"));
        if add != 0 {
            self.guard(format_args!("~{}", at.code), "R_DICT", span);
        }
        Ok(at)
    }

    pub(super) fn key(&mut self, d: &'a Node<'a>, i: &'a Node<'a>) -> Result<Buffer> {
        let (root, d) = self.table(d)?;
        let index = self.typed(i, U64)?.code;
        self.guard(format_args!("{index} < {d}[L_LEN]"), "R_BOUNDS", i.span);
        let (name, len) = (self.id(), self.id());
        self.line(format_args!(
            "uint64_t {len}; const uint8_t *const {name} = l_key_at({d}, {index}, &{len});"
        ));
        Ok(Buffer {
            root,
            name,
            len,
            known: None,
            ty: Ty::U(8),
            writable: false,
            bit: None,
        })
    }
}
