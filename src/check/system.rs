//! Services of the operating system and cryptography. The program owns every
//! buffer, and a secret key is never a literal.
use super::*;

/// Bytes of a nonce and a tag around every sealed message.
const SEAL: u64 = 28;

fn literal<'a>(n: &'a Node) -> Result<&'a str> {
    match &n.form {
        Form::Text(s) if !s.contains('\0') => Ok(s),
        _ => Err(n.span.err("E_TYPE", "expected a NUL-free string literal")),
    }
}

/// Whether a literal is an address that `http_get` can open.
fn url(s: &str) -> bool {
    let Some(("http" | "https", rest)) = s.split_once("://") else {
        return false;
    };
    let (host, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let (host, port) = match host.split_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().unwrap_or(0)),
        None => (host, 80),
    };
    let named = |c: u8| c.is_ascii_alphanumeric() || b".-".contains(&c);
    let plain = |c: u8| c.is_ascii_graphic() && c != b'#' && c != b'\\';
    port != 0
        && (1..=253).contains(&host.len())
        && host.bytes().all(named)
        && path.len() <= 8192
        && path.bytes().all(plain)
}

impl<'a> Check<'a> {
    pub(super) fn service(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Ty> {
        let (uses, effect) = match op {
            "file_read" | "file_write" | "dir_create" | "dir_list" | "sql_i64" => (SYSTEM, FS),
            "http_get" => (SYSTEM, NET),
            "compress" | "decompress" => (SYSTEM, 0),
            "key_save" | "key_load" | "key_remove" => (SYSTEM, VAULT),
            _ => (0, 0),
        };
        self.body.uses |= uses;
        self.body.effects |= effect;
        let bad = || span.err("E_ARITY", format!("invalid arguments for '{op}'"));
        // The last buffer receives the result and must be a different one.
        let (sources, out) = match (op, args) {
            ("utf8_len" | "utf8_valid" | "json_valid" | "dir_create", [_])
            | ("text_eq" | "text_lt" | "file_write", [_, _]) => (args, None),
            (
                "copy" | "file_read" | "dir_list" | "json_quote" | "json_unquote" | "compress"
                | "decompress",
                [_, out],
            )
            | ("json_get", [_, _, out]) => (&args[..args.len() - 1], Some(out)),
            ("key_load" | "key_save" | "key_remove", [key, rest @ ..]) => {
                if !(1..=128).contains(&literal(key)?.len()) {
                    return Err(key.span.err("E_LENGTH", "expected 1 to 128 UTF-8 bytes"));
                }
                match rest {
                    [] if op == "key_remove" => {}
                    [data] if op != "key_remove" => {
                        self.bytes(data, op == "key_load")?;
                    }
                    _ => return Err(bad()),
                }
                return Ok(Ty::Bool);
            }
            ("sql_i64", [file, statement, rest @ ..]) if rest.len() <= 1 => {
                literal(file)?;
                literal(statement)?;
                if let [value] = rest {
                    self.typed(value, I64)?;
                }
                return Ok(I64);
            }
            ("http_get", [address, out]) => {
                if !url(literal(address)?) {
                    return Err(span.err(
                        "E_URL",
                        "expected http[s]://host[:port]/path with ASCII host and escaped path",
                    ));
                }
                self.bytes(out, true)?;
                return Ok(U64);
            }
            _ => return Err(bad()),
        };
        let mut roots = Vec::new();
        for x in sources {
            roots.push(self.bytes(x, false)?.root);
        }
        if let Some(out) = out
            && roots.contains(&self.bytes(out, true)?.root)
        {
            return Err(span.err("E_ALIAS", "use a distinct destination buffer"));
        }
        let truth = [
            "utf8_valid",
            "json_valid",
            "dir_create",
            "text_eq",
            "text_lt",
            "file_write",
        ];
        Ok(if truth.contains(&op) { Ty::Bool } else { U64 })
    }

    pub(super) fn crypto(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Ty> {
        match (op, args) {
            ("print_hex", [a]) => {
                self.bytes(a, false)?;
                self.body.effects |= OUTPUT;
                return Ok(Ty::Unit);
            }
            ("wipe", [a]) => {
                self.bytes(a, true)?;
                return Ok(Ty::Unit);
            }
            _ => {}
        }
        self.body.uses |= CRYPTO | SYSTEM;
        match (op, args) {
            ("random_bytes", [a]) => {
                self.bytes(a, true)?;
                self.body.effects |= RANDOM;
            }
            ("aes_seal" | "aes_open", _) => return self.aes(op == "aes_seal", args, span),
            ("sha256", [data, out]) => self.hash(None, data, out)?,
            ("hmac_sha256", [key, data, out]) => {
                let key = self.bytes(key, false)?.root;
                self.hash(Some(key), data, out)?;
            }
            _ => return Err(span.err("E_ARITY", format!("incorrect argument count for '{op}'"))),
        }
        Ok(Ty::Unit)
    }

    fn aes(&mut self, seal: bool, args: &'a [Node<'a>], span: Span) -> Result<Ty> {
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
        let shared = |b: Buffer| b.root == out.root || b.root == k.root;
        if shared(input) || k.root == out.root || aad.is_some_and(shared) {
            return Err(span.err(
                "E_ALIAS",
                "AES key and destination each need a separate buffer",
            ));
        }
        if k.known.is_some_and(|n| n != 32) {
            let text = "AES-256 requires exactly 32 key bytes";
            return Err(key.span.err("E_LENGTH", text));
        }
        let (plain, packet) = if seal { (input, out) } else { (out, input) };
        let fits = |n: u64| n >= SEAL && plain.known.is_none_or(|p| p + SEAL == n);
        if packet.known.is_some_and(|n| !fits(n)) {
            return Err(dst.span.err(
                "E_LENGTH",
                "AES packet must be exactly 28 bytes longer than plaintext",
            ));
        }
        if seal {
            self.body.effects |= RANDOM;
        }
        Ok(if seal { Ty::Unit } else { Ty::Bool })
    }

    fn hash(&mut self, key: Option<Origin>, data: &'a Node<'a>, out: &'a Node<'a>) -> Result<()> {
        let mut source = None;
        if self.stream(data) && data.call()?.0 == "chunks" {
            self.open_stream(data)?;
            self.input = Input::Free;
        } else {
            source = Some(self.bytes(data, false)?.root);
        }
        let dst = self.bytes(out, true)?;
        if [key, source].contains(&Some(dst.root)) {
            let text = "hash output must use a separate buffer";
            return Err(out.span.err("E_ALIAS", text));
        }
        if dst.known.is_some_and(|n| n != 32) {
            return Err(out.span.err("E_LENGTH", "expected exactly 32 output bytes"));
        }
        Ok(())
    }
}
