use super::*;
pub(super) fn literal_text<'a>(n: &'a Node) -> Result<&'a str> {
    if let Form::Text(s) = &n.form
        && !s.contains('\0')
    {
        return Ok(s);
    }
    Err(n.span.err("E_TYPE", "expected a NUL-free string literal"))
}
pub(super) fn wide(s: &str) -> String {
    let mut t = String::from("L\"");
    for u in s.encode_utf16() {
        write!(t, "\\x{u:04x}").unwrap();
    }
    t.push('"');
    t
}
fn cstr(s: &str) -> String {
    let mut t = String::from("\"");
    for b in s.bytes() {
        write!(t, "\\{b:03o}").unwrap();
    }
    t.push('"');
    t
}
impl<'a> Lower<'a> {
    pub(super) fn string(&self, n: &Node, s: &str) -> Buffer {
        Buffer {
            root: Origin::Site(n.span.start),
            ty: Ty::U(8),
            writable: false,
            bit: None,
            known: Some(s.len() as u64),
            name: if self.emit {
                format!("((const uint8_t *){})", cstr(s))
            } else {
                String::new()
            },
            len: self.code(format_args!("{}ULL", s.len())),
        }
    }
    pub(super) fn service(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Value> {
        let (feature, effect) = match op {
            "file_read" | "file_write" | "dir_create" | "dir_list" => (FILES, FS),
            "http_get" => (HTTP, NET),
            "sql_i64" => (SQL, FS),
            "compress" | "decompress" => (PACK, 0),
            "key_save" | "key_load" | "key_remove" => (KEYS, VAULT),
            "json_get" | "json_valid" | "json_quote" | "json_unquote" => (JSON | TEXT, 0),
            _ => (TEXT, 0),
        };
        self.body.features |= feature;
        self.body.effects |= effect;
        let distinct = |a: &Buffer, b: &Buffer| {
            if a.root == b.root {
                Err(span.err("E_ALIAS", "use a distinct destination buffer"))
            } else {
                Ok(())
            }
        };
        let malformed = || span.err("E_ARITY", format!("invalid arguments for '{op}'"));
        let (ty, call) = match (op, args) {
            ("utf8_len" | "utf8_valid" | "json_valid" | "dir_create", [src]) => {
                let a = self.bytes(src, false)?;
                let data = format!("{},{}", a.name, a.len);
                match op {
                    "dir_create" => (Ty::Bool, format!("l_dir_create({data})")),
                    "json_valid" => (
                        Ty::Bool,
                        format!("l_parse_json({data},0,0,0,0)!=UINT64_MAX"),
                    ),
                    "utf8_valid" => (Ty::Bool, format!("l_utf8({data})!=UINT64_MAX")),
                    _ => (U64, format!("l_utf8({data})")),
                }
            }
            ("text_eq" | "text_lt" | "file_write", [left, right]) => {
                let a = self.bytes(left, false)?;
                let b = self.bytes(right, false)?;
                if op == "text_lt" {
                    self.modern("text in order");
                }
                let name = if op == "file_write" {
                    "l_file_write"
                } else {
                    "l_equal"
                };
                (
                    Ty::Bool,
                    format!("{name}({},{},{},{})", a.name, a.len, b.name, b.len),
                )
            }
            ("json_get", [source, key, dest]) => {
                let a = self.bytes(source, false)?;
                let k = self.bytes(key, false)?;
                let b = self.bytes(dest, true)?;
                distinct(&a, &b)?;
                distinct(&k, &b)?;
                (
                    U64,
                    format!(
                        "l_parse_json({},{},{},{},{},{})",
                        a.name, a.len, k.name, k.len, b.name, b.len
                    ),
                )
            }
            (
                "copy" | "file_read" | "dir_list" | "json_quote" | "json_unquote" | "compress"
                | "decompress",
                [source, dest],
            ) => {
                let a = self.bytes(source, false)?;
                let b = self.bytes(dest, true)?;
                distinct(&a, &b)?;
                let data = format!("{},{},{},{}", a.name, a.len, b.name, b.len);
                let name = match op {
                    "json_quote" => "quote",
                    "json_unquote" => "unquote",
                    "compress" | "decompress" => {
                        return Ok(self.eval(
                            U64,
                            format_args!("l_pack({},{data})", u8::from(op == "decompress")),
                        ));
                    }
                    _ => op,
                };
                (U64, format!("l_{name}({data})"))
            }
            ("key_load" | "key_save" | "key_remove", [key, rest @ ..]) => {
                let id = literal_text(key)?;
                if id.is_empty() || id.len() > 128 {
                    return Err(key.span.err("E_LENGTH", "expected 1 to 128 UTF-8 bytes"));
                }
                let id = wide(&format!("Larp/{id}"));
                match (op, rest) {
                    ("key_remove", []) => {
                        (Ty::Bool, format!("CredDeleteW({id},CRED_TYPE_GENERIC,0)"))
                    }
                    ("key_save" | "key_load", [data]) => {
                        let a = self.bytes(data, op == "key_load")?;
                        (Ty::Bool, format!("l_{op}({id},{},{})", a.name, a.len))
                    }
                    _ => return Err(malformed()),
                }
            }
            ("sql_i64", [file, stmt, tail @ ..]) if tail.len() <= 1 => {
                let path = cstr(literal_text(file)?);
                let sql = cstr(literal_text(stmt)?);
                let bind = if let [param] = tail {
                    self.typed(param, Ty::I(64))?.code
                } else {
                    "0".into()
                };
                (
                    Ty::I(64),
                    format!("l_sql({path},{sql},{},{bind})", tail.len()),
                )
            }
            ("http_get", [url, dest]) => {
                let url = literal_text(url)?;
                let bad = || {
                    span.err(
                        "E_URL",
                        "expected http[s]://host[:port]/path with ASCII host and escaped path",
                    )
                };
                let (scheme, rest) = url.split_once("://").ok_or_else(bad)?;
                let tls = match scheme {
                    "https" => true,
                    "http" => false,
                    _ => return Err(bad()),
                };
                let cut = rest.find(['/', '?']).unwrap_or(rest.len());
                let (host, path) = rest.split_at(cut);
                let (host, port) = if let Some((host, port)) = host.split_once(':') {
                    (
                        host,
                        port.parse::<u16>()
                            .ok()
                            .filter(|n| *n > 0)
                            .ok_or_else(bad)?,
                    )
                } else {
                    (host, if tls { 443 } else { 80 })
                };
                if host.is_empty()
                    || host.len() > 253
                    || !host
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
                    || path.len() > 8192
                    || !path
                        .bytes()
                        .all(|c| c.is_ascii_graphic() && c != b'#' && c != b'\\')
                {
                    return Err(bad());
                }
                let path = if path.starts_with('/') {
                    path.to_owned()
                } else {
                    format!("/{path}")
                };
                let b = self.bytes(dest, true)?;
                (
                    U64,
                    format!(
                        "l_get_url({},{port},{},{},{},{})",
                        wide(host),
                        wide(&path),
                        u8::from(tls),
                        b.name,
                        b.len
                    ),
                )
            }
            _ => return Err(malformed()),
        };
        Ok(self.eval(ty, call))
    }
}
