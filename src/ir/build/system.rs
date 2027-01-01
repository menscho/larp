//! Windows services. The checker has established effects and buffer ownership.
use super::*;
use crate::storage::{Layout, Lifetimes};

macro_rules! services {
    ($($name:ident => $symbol:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Sys { $($name),* }

        impl Sys {
            pub fn symbol(self) -> &'static str {
                match self { $(Self::$name => $symbol),* }
            }
        }
    };
}

services! {
    JsonValid => "host_json_valid",
    JsonGet => "host_json_get",
    JsonQuote => "host_json_quote",
    JsonUnquote => "host_json_unquote",
    Get => "win_get",
    Sql => "win_sql",
    KeyLoad => "win_key_load",
    KeySave => "win_key_save",
    KeyRemove => "win_key_remove",
    Window => "sys_window",
    Limit => "sys_limit",
    Visible => "sys_visible",
    Next => "sys_next",
    Destroy => "sys_destroy",
    Close => "sys_close",
    Text => "sys_text",
    Hex => "sys_hex",
    Show => "sys_show",
    Int => "sys_int",
    Bool => "sys_bool",
    Common => "win_common",
    App => "win_app",
    Start => "win_start",
    Event => "win_event",
    Tray => "win_tray",
    Item => "win_item",
    Bitmap => "win_bitmap",
    Canvas => "win_canvas",
    Timer => "win_timer",
    Accept => "win_accept",
    Drop => "win_drop",
    Bytes => "win_bytes",
    Receive => "win_receive",
    Launch => "win_launch",
    Selection => "win_selection",
    Picker => "win_picker",
    Cpu => "win_cpu",
    Ram => "win_ram",
    Meter => "win_meter",
    Parallel => "win_parallel",
    Pack => "win_pack",
    FileRead => "win_file_read",
    FileWrite => "win_file_write",
    DirCreate => "win_dir_create",
    DirList => "win_dir_list",
    Random => "sys_random",
    Hash => "sys_hash",
    HashInput => "sys_hash_input",
    Gcm => "sys_gcm",
}

impl<'a> Builder<'a> {
    // The checker budgets bytes after the last use of each view. Treat
    // other live storage as a prefix that this sequence cannot reclaim.
    fn byte_layout(&self) -> Layout {
        let mut layout = Layout::default();
        layout.reserve(&mut Layout::default(), Ty::U(8), self.active);
        layout
    }

    pub(super) fn byte_buffer(&mut self, id: &Node, n: u64, plan: &mut Lifetimes) -> R<Src> {
        let (at, _) = plan.allocate(
            id.name().unwrap(),
            Ty::U(8),
            n as u32,
            &mut self.byte_layout(),
            &mut Layout::default(),
        );
        self.storage_at(at, n, true, id)
    }

    pub(super) fn expire_bytes(&mut self, plan: &mut Lifetimes, i: usize) {
        let mut layout = self.byte_layout();
        plan.expire(i, &mut layout);
        self.active = layout.bytes() as u32;
    }

    pub(super) fn service(&mut self, f: Sys, args: &[Src], ty: Ty) -> R<Val> {
        let [v] = self.host(Host::Sys(f), args, [ty]);
        Ok(Val::new(ty, v))
    }

    fn cstr(&mut self, s: &str) -> Src {
        let p = self.text(s.as_bytes()).base;
        self.m.data.push(0);
        p
    }

    pub(super) fn wide(&mut self, s: &str) -> Src {
        let bytes: Vec<_> = s
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        self.m.data.resize(self.m.data.len().next_multiple_of(2), 0);
        self.text(&bytes).base
    }

    pub(super) fn worker(&mut self, n: &Node) -> R<Src> {
        let Some(&j) = n.name().ok().and_then(|name| self.symbols.get(name)) else {
            return self.no("worker", n);
        };
        self.signature(j);
        if self.groups[j] == 0 {
            return Ok(Src::K(j as u64));
        }
        self.workers.push(j);
        Ok(Src::K(
            (self.functions.len() + self.workers.len() - 1) as u64,
        ))
    }

    fn bytes_or_null(&mut self, n: Option<&'a Node<'a>>) -> R<(Src, Src)> {
        let Some(n) = n else {
            return Ok((Src::K(0), Src::K(0)));
        };
        let b = self.buffer(n)?;
        Ok((b.base, b.len))
    }

    pub(super) fn system(&mut self, op: &str, args: &'a [Node<'a>], n: &'a Node<'a>) -> R<Val> {
        let at = n.span.start;
        match (op, args) {
            ("json_get", [src, key, dst]) => {
                let a = self.buffer(src)?;
                let k = self.buffer(key)?;
                let b = self.buffer(dst)?;
                return self.service(
                    Sys::JsonGet,
                    &[a.base, a.len, k.base, k.len, b.base, b.len],
                    U64,
                );
            }
            ("json_valid", [src]) => {
                let a = self.buffer(src)?;
                return self.service(Sys::JsonValid, &[a.base, a.len], Ty::Bool);
            }
            ("compress" | "decompress", [src, dst]) => {
                let a = self.buffer(src)?;
                let b = self.buffer(dst)?;
                return self.service(
                    Sys::Pack,
                    &[
                        Src::K((op == "decompress").into()),
                        a.base,
                        a.len,
                        b.base,
                        b.len,
                    ],
                    U64,
                );
            }
            ("http_get", [url, dst]) => {
                let Form::Text(s) = &url.form else {
                    return self.no(op, n);
                };
                let Some((scheme, rest)) = s.split_once("://") else {
                    return self.no(op, n);
                };
                let tls = scheme == "https";
                let (host, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
                let (host, port) = match host.split_once(':') {
                    Some((name, port)) => (name, port.parse::<u16>().unwrap()),
                    None => (host, if tls { 443 } else { 80 }),
                };
                let host = self.wide(host);
                let path = if path.starts_with('/') {
                    self.wide(path)
                } else {
                    self.wide(&format!("/{path}"))
                };
                let out = self.buffer(dst)?;
                return self.service(
                    Sys::Get,
                    &[
                        host,
                        Src::K(port.into()),
                        path,
                        Src::K(tls.into()),
                        out.base,
                        out.len,
                    ],
                    U64,
                );
            }
            ("sql_i64", [file, stmt, tail @ ..]) => {
                let (Form::Text(file), Form::Text(sql)) = (&file.form, &stmt.form) else {
                    return self.no(op, n);
                };
                let file = self.cstr(file);
                let sql = self.cstr(sql);
                let arg = if let [v] = tail {
                    self.typed(v, Ty::I(64))?.one
                } else {
                    Src::K(0)
                };
                return self.service(
                    Sys::Sql,
                    &[file, sql, Src::K(tail.len() as u64), arg],
                    Ty::I(64),
                );
            }
            ("key_save" | "key_load" | "key_remove", [key, rest @ ..]) => {
                let Form::Text(s) = &key.form else {
                    return self.no(op, n);
                };
                let id = self.wide(&format!("Larp/{s}"));
                if let [data] = rest {
                    let b = self.buffer(data)?;
                    let f = if op == "key_save" {
                        Sys::KeySave
                    } else {
                        Sys::KeyLoad
                    };
                    return self.service(f, &[id, b.base, b.len], Ty::Bool);
                }
                return self.service(Sys::KeyRemove, &[id], Ty::Bool);
            }
            ("parallel_sum", [name, lo, hi, rest @ ..]) => {
                let f = self.worker(name)?;
                let a = self.typed(lo, U64)?;
                let a = self.pin(a, std::slice::from_ref(hi)).one;
                let b = self.word(hi)?;
                let count = rest.first().and_then(|x| self.constant(x)).unwrap_or(4);
                return self.service(Sys::Parallel, &[f, a, b, Src::K(count)], U64);
            }
            ("dir_create", [path]) => {
                let p = self.buffer(path)?;
                return self.service(Sys::DirCreate, &[p.base, p.len], Ty::Bool);
            }
            ("file_read" | "file_write" | "dir_list" | "json_quote" | "json_unquote", [a, b]) => {
                let a = self.buffer(a)?;
                let b = self.buffer(b)?;
                let (f, ty) = match op {
                    "json_quote" => (Sys::JsonQuote, U64),
                    "json_unquote" => (Sys::JsonUnquote, U64),
                    "file_read" => (Sys::FileRead, U64),
                    "file_write" => (Sys::FileWrite, Ty::Bool),
                    _ => (Sys::DirList, U64),
                };
                return self.service(f, &[a.base, a.len, b.base, b.len], ty);
            }
            ("random_bytes", [dst]) => {
                let b = self.buffer(dst)?;
                let [ok] = self.host(Host::Sys(Sys::Random), &[b.base, b.len], [Ty::Bool]);
                self.guard(Bin::Ne, Ty::Bool, ok, Src::K(0), "R_CRYPTO", at);
            }
            ("sha256" | "hmac_sha256", [key @ .., data, dst]) => {
                let (key, kn) = self.bytes_or_null(key.first())?;
                let saved = self.active;
                let (f, p, len) = if let Ok(("chunks", tail)) = data.call()
                    && self.stream(data)
                {
                    let cap = match tail {
                        [] => 65536,
                        [k] if let Some(cap) = self.constant(k) => cap,
                        _ => return self.no(op, n),
                    };
                    (
                        Sys::HashInput,
                        self.storage_at(self.active, cap, false, data)?,
                        Src::K(cap),
                    )
                } else {
                    let data = self.buffer(data)?;
                    (Sys::Hash, data.base, data.len)
                };
                let out = self.buffer(dst)?;
                self.guard(
                    Bin::Eq,
                    U64,
                    out.len,
                    Src::K(32),
                    "R_BOUNDS",
                    dst.span.start,
                );
                let [ok] = self.host(Host::Sys(f), &[key, kn, p, len, out.base], [Ty::Bool]);
                self.guard(Bin::Ne, Ty::Bool, ok, Src::K(0), "R_CRYPTO", at);
                self.active = saved;
            }
            ("aes_seal" | "aes_open", [key, src, extra @ .., dst]) => {
                let seal = op == "aes_seal";
                let k = self.buffer(key)?;
                let input = self.buffer(src)?;
                let (aad, size) = self.bytes_or_null(extra.first())?;
                let out = self.buffer(dst)?;
                let (plain, packet) = if seal { (input, out) } else { (out, input) };
                self.guard(Bin::Eq, U64, k.len, Src::K(32), "R_BOUNDS", at);
                let expected = self.bin(Bin::Add, U64, plain.len, Src::K(28));
                self.guard(Bin::Eq, U64, expected, packet.len, "R_BOUNDS", at);
                let [status] = self.host(
                    Host::Sys(Sys::Gcm),
                    &[
                        Src::K(seal.into()),
                        k.base,
                        input.base,
                        plain.len,
                        aad,
                        size,
                        out.base,
                    ],
                    [Ty::I(64)],
                );
                self.guard(Bin::Ge, Ty::I(64), status, Src::K(0), "R_CRYPTO", at);
                if !seal {
                    return Ok(Val::new(
                        Ty::Bool,
                        self.bin(Bin::Ne, Ty::I(64), status, Src::K(0)),
                    ));
                }
            }
            ("window" | "app" | "windows", _) => return self.windows(op, args, n),
            _ => return self.widget(op, args, n),
        }
        Ok(Val::unit())
    }
}
