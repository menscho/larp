//! OS-provided cryptography with caller-owned byte buffers. No inferred
//! output allocation, and no secret keys embedded as key literals.
use super::*;

impl<'a> Lower<'a> {
    pub(super) fn bytes(&mut self, n: &'a Node<'a>, write: bool) -> Result<Buffer> {
        let b = self.buffer(n, write)?;
        b.ty.expect(Ty::U(8), n.span)?;
        Ok(b)
    }

    pub(super) fn crypto(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Value> {
        match (op, args) {
            ("print_hex", [a]) => {
                let b = self.bytes(a, false)?;
                self.body.hex = true;
                self.body.effects |= OUTPUT;
                self.line(format_args!("l_print_hex({},{});", b.name, b.len));
            }
            ("wipe", [a]) => {
                let b = self.bytes(a, true)?;
                self.line(format_args!("l_wipe({},{});", b.name, b.len));
            }
            ("random_bytes", [a]) => {
                let b = self.bytes(a, true)?;
                self.body.crypto = true;
                self.body.effects |= RANDOM;
                self.guard(
                    format_args!(
                        "{} == 0 || BCryptGenRandom(0,{},(unsigned){},L_SYSTEM_RNG) == 0",
                        b.len, b.name, b.len
                    ),
                    "R_CRYPTO",
                    span,
                );
            }
            ("aes_seal" | "aes_open", _) => return self.aes(op == "aes_seal", args, span),
            ("sha256", [data, out]) => self.hash(None, data, out, span)?,
            ("hmac_sha256", [key, data, out]) => {
                let key = self.bytes(key, false)?;
                self.hash(Some(key), data, out, span)?;
            }
            _ => return Err(span.err("E_ARITY", format!("incorrect argument count for '{op}'"))),
        }
        Ok(Value::unit())
    }

    fn aes(&mut self, seal: bool, args: &'a [Node<'a>], span: Span) -> Result<Value> {
        let [key, src, extra @ .., dst] = args else {
            return Err(span.err(
                "E_ARITY",
                "use (aes_seal|aes_open key source [aad] destination)",
            ));
        };
        if extra.len() > 1 {
            return Err(span.err("E_ARITY", "expected at most one associated-data buffer"));
        }
        let k = self.bytes(key, false)?;
        let input = self.bytes(src, false)?;
        let aad = extra.first().map(|a| self.bytes(a, false)).transpose()?;
        let out = self.bytes(dst, true)?;
        if k.root == input.root
            || k.root == out.root
            || input.root == out.root
            || aad
                .as_ref()
                .is_some_and(|b| b.root == out.root || b.root == k.root)
        {
            return Err(span.err(
                "E_ALIAS",
                "AES key and destination each need a separate buffer",
            ));
        }
        if k.known.is_some_and(|n| n != 32) {
            return Err(key
                .span
                .err("E_LENGTH", "AES-256 requires exactly 32 key bytes"));
        }
        let (plain, packet) = if seal { (&input, &out) } else { (&out, &input) };
        if packet.known.is_some_and(|n| n < 28)
            || plain
                .known
                .zip(packet.known)
                .is_some_and(|(p, c)| p + 28 != c)
        {
            return Err(dst.span.err(
                "E_LENGTH",
                "AES packet must be exactly 28 bytes longer than plaintext",
            ));
        }
        self.body.crypto = true;
        self.body.aes = true;
        if seal {
            self.body.effects |= RANDOM;
        }
        self.guard(
            format_args!("{} == 32 && {} + 28ULL == {}", k.len, plain.len, packet.len),
            "R_BOUNDS",
            span,
        );
        let (a, size) = aad
            .as_ref()
            .map(|b| (b.name.as_str(), b.len.as_str()))
            .unwrap_or(("0", "0"));
        let status = self.eval(
            I32,
            format_args!(
                "l_gcm({}, {}, {}, (unsigned){}, {a}, (unsigned){size}, {})",
                u8::from(seal),
                k.name,
                input.name,
                plain.len,
                out.name
            ),
        );
        self.guard(format_args!("{} >= 0", status.code), "R_CRYPTO", span);
        if seal {
            Ok(Value::unit())
        } else {
            Ok(self.eval(Ty::Bool, status.code))
        }
    }

    fn hash(
        &mut self,
        key: Option<Buffer>,
        data: &'a Node<'a>,
        out: &'a Node<'a>,
        span: Span,
    ) -> Result<()> {
        self.body.crypto = true;
        let saved = self.active;
        let stream = self.stream(data) && data.call()?.0 == "chunks";
        let mut origin = None;
        let (p, len) = if let Form::Text(s) = &data.form {
            let mut lit = String::new();
            if self.emit {
                lit.push_str("(const uint8_t *)\"");
                for byte in s.bytes() {
                    write!(lit, "\\{byte:03o}").unwrap();
                }
                lit.push('"');
            }
            (lit, self.code(s.len()))
        } else if stream {
            let (_, n) = self.stream_capacity(data)?;
            self.body.effects |= INPUT;
            (self.storage(Ty::U(8), n, false, data.span)?, self.code(n))
        } else {
            let b = self.bytes(data, false)?;
            origin = Some(b.root);
            (b.name, b.len)
        };
        let dst = self.bytes(out, true)?;
        if Some(dst.root) == origin || key.as_ref().is_some_and(|k| k.root == dst.root) {
            return Err(out
                .span
                .err("E_ALIAS", "hash output must use a separate buffer"));
        }
        if dst.known.is_some_and(|n| n != 32) {
            return Err(out.span.err("E_LENGTH", "expected exactly 32 output bytes"));
        }
        self.guard(format_args!("{} == 32", dst.len), "R_BOUNDS", out.span);
        let (alg, k, kn) = match &key {
            Some(b) => ("L_HMAC_SHA256", b.name.as_str(), b.len.as_str()),
            None => ("L_SHA256", "0", "0"),
        };
        let (function, tail) = if stream {
            ("l_hash_input", ")")
        } else {
            ("BCryptHash", ",32) == 0")
        };
        self.guard(
            format_args!(
                "{function}({alg},{k},(unsigned){kn},{p},(unsigned){len},{}{tail}",
                dst.name
            ),
            "R_CRYPTO",
            span,
        );
        self.active = saved;
        Ok(())
    }
}
