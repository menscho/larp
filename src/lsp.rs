//! Language Server Protocol over stdio: one text per URI, full sync.
use crate::{
    advisor, diagnose,
    json::{self, Value, json},
    memory::{HashMap, HashSet},
    program::{self, Goal},
    syntax::{self, Form, Node, Result},
};
use std::io::{self, BufRead, Write};

const MAX_BODY: usize = 64 << 20;
const MAX_HEADER: usize = 8192;

struct Doc {
    text: String,
    version: Value,
}

#[derive(Default)]
struct Server {
    docs: HashMap<String, Doc>,
    /// Kept from initialize; none of the client's capabilities are required.
    #[allow(dead_code)]
    capabilities: Value,
    shutdown: bool,
}

/// Read one header line, bounded so bad input cannot grow without limit.
fn read_line(r: &mut impl BufRead, out: &mut Vec<u8>) -> io::Result<usize> {
    let mut total = 0;
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            return Ok(total);
        }
        if let Some(i) = buf.iter().position(|&b| b == b'\n') {
            if total + i + 1 > MAX_HEADER {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "long header"));
            }
            out.extend_from_slice(&buf[..=i]);
            r.consume(i + 1);
            return Ok(total + i + 1);
        }
        if total + buf.len() > MAX_HEADER {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "long header"));
        }
        let n = buf.len();
        out.extend_from_slice(buf);
        r.consume(n);
        total += n;
    }
}

/// One framed message body, or nothing at clean end of input.
fn read_message(r: &mut impl BufRead) -> std::result::Result<Option<Vec<u8>>, ()> {
    let mut length = None;
    loop {
        let mut line = Vec::new();
        let n = read_line(r, &mut line).map_err(|_| ())?;
        if n == 0 {
            return if length.is_none() { Ok(None) } else { Err(()) };
        }
        while matches!(line.last(), Some(b'\n' | b'\r')) {
            line.pop();
        }
        if line.is_empty() {
            break;
        }
        let Ok(text) = std::str::from_utf8(&line) else {
            return Err(());
        };
        if let Some((name, value)) = text.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            let len = value.trim().parse::<usize>().map_err(|_| ())?;
            if len > MAX_BODY {
                return Err(());
            }
            length = Some(len);
        }
    }
    let len = length.ok_or(())?;
    let mut body = vec![0; len];
    r.read_exact(&mut body).map_err(|_| ())?;
    Ok(Some(body))
}

fn send(out: &mut impl Write, value: &Value) -> io::Result<()> {
    let mut body = String::new();
    value.write(&mut body);
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(body.as_bytes())?;
    out.flush()
}

fn send_result(out: &mut impl Write, id: &Value, value: Value) -> io::Result<()> {
    send(out, &json!({"jsonrpc":"2.0","id":id,"result":value}))
}

fn send_error(out: &mut impl Write, id: &Value, code: i32, message: &str) -> io::Result<()> {
    send(
        out,
        &json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}),
    )
}

/// Zero-based line and UTF-16 code-unit character of a byte offset.
fn pos(source: &str, at: usize) -> (u64, u64) {
    let at = source.floor_char_boundary(at.min(source.len()));
    let prefix = &source[..at];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() as u64;
    let start = prefix.rfind('\n').map_or(0, |i| i + 1);
    (line, source[start..at].encode_utf16().count() as u64)
}

/// Byte offset of a zero-based line and UTF-16 character.
fn byte_at(source: &str, line: u64, character: u64) -> Option<usize> {
    let mut at = 0;
    let mut n = 0;
    while n < line {
        at += source[at..].find('\n')? + 1;
        n += 1;
    }
    let end = source[at..].find('\n').map_or(source.len(), |i| at + i);
    let (mut units, mut out) = (0, at);
    for ch in source[at..end].chars() {
        if units >= character {
            break;
        }
        units += ch.len_utf16() as u64;
        out += ch.len_utf8();
    }
    Some(out)
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn word_at(source: &str, at: usize) -> Option<&str> {
    let bytes = source.as_bytes();
    let at = at.min(bytes.len());
    let start = if at < bytes.len() && is_ident(bytes[at]) {
        at
    } else if at > 0 && is_ident(bytes[at - 1]) {
        at - 1
    } else {
        return None;
    };
    let mut lo = start;
    while lo > 0 && is_ident(bytes[lo - 1]) {
        lo -= 1;
    }
    let mut hi = start + 1;
    while hi < bytes.len() && is_ident(bytes[hi]) {
        hi += 1;
    }
    Some(&source[lo..hi])
}

/// The text before the cursor in its line, after the last delimiter.
fn prefix_at(source: &str, at: usize) -> &str {
    let start = source[..at].rfind('\n').map_or(0, |i| i + 1);
    let line = &source[start..at];
    let cut = line
        .char_indices()
        .rev()
        .find(|&(_, c)| c.is_whitespace() || matches!(c, '(' | ')' | '"' | ';'))
        .map_or(0, |(i, c)| i + c.len_utf8());
    &line[cut..]
}

/// The name and kind of a top-level definition.
fn def<'n, 's>(n: &'n Node<'s>) -> Option<(&'static str, &'n str)> {
    let (op, args) = n.call().ok()?;
    let kind = match op {
        "extern" | "import" => {
            let name = match &args.first()?.form {
                Form::Text(s) => s.as_ref(),
                _ => return None,
            };
            let kind = if op == "extern" { "extern" } else { "import" };
            return Some((kind, name));
        }
        "struct" => "struct",
        "enum" => "enum",
        "result" => "result",
        "fn" => "fn",
        "test" => "test",
        _ => return None,
    };
    Some((kind, args.first()?.name().ok()?))
}

fn find_def<'n, 's>(nodes: &'n [Node<'s>], name: &str) -> Option<(&'static str, &'n Node<'s>)> {
    nodes.iter().find_map(|n| {
        let (kind, found) = def(n)?;
        (found == name).then_some((kind, n))
    })
}

fn signature(node: &Node) -> String {
    match node.call() {
        Ok(("fn", [name, params, ret, ..])) => {
            let mut text = format!("(fn {} ", name.atom().unwrap_or(""));
            params.compact(&mut text);
            text.push(' ');
            ret.compact(&mut text);
            text.push(')');
            text
        }
        Ok(("test", [name, ..])) => format!("(test {})", name.atom().unwrap_or("")),
        _ => syntax::compact(std::slice::from_ref(node)),
    }
}

fn usage_text(value: &Value) -> String {
    match value {
        Value::Text(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => value.to_string(),
    }
}

fn lsp_diagnostic(source: &str, d: &Value) -> Value {
    let start = d["start"].as_u64().unwrap_or(0) as usize;
    let end = (d["end"].as_u64().unwrap_or(start as u64) as usize).max(start);
    let (sl, sc) = pos(source, start);
    let (el, ec) = pos(source, end);
    let mut message = d["message"].as_str().unwrap_or("").to_owned();
    if let Some(hint) = d["hint"].as_str()
        && !hint.is_empty()
    {
        message.push_str("\n\nhint: ");
        message.push_str(hint);
    }
    if let Some(similar) = d["similar"].as_str()
        && !similar.is_empty()
        && !message.contains(similar)
    {
        message.push_str("\ndid you mean '");
        message.push_str(similar);
        message.push_str("'?");
    }
    json!({
        "range": {"start": {"line": sl, "character": sc}, "end": {"line": el, "character": ec}},
        "severity": 1,
        "source": "larp",
        "code": d["code"].as_str().unwrap_or(""),
        "message": message
    })
}

fn diagnostics(source: &str) -> Vec<Value> {
    let found = match syntax::parse(source) {
        Ok(nodes) => match program::compile(&nodes, Goal::Check, None, None) {
            Ok(_) => return Vec::new(),
            Err(e) => diagnose::all(&e, source),
        },
        Err(e) => diagnose::all(&e, source),
    };
    found.iter().map(|d| lsp_diagnostic(source, d)).collect()
}

fn check(server: &Server, out: &mut impl Write, uri: &str) {
    let Some(doc) = server.docs.get(uri) else {
        return;
    };
    let params = json!({
        "uri": uri,
        "version": doc.version.clone(),
        "diagnostics": diagnostics(&doc.text)
    });
    let _ = send(
        out,
        &json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":params}),
    );
}

fn hover(server: &Server, params: &Value) -> Option<Value> {
    let uri = params["textDocument"]["uri"].as_str()?;
    let doc = server.docs.get(uri)?;
    let at = byte_at(
        &doc.text,
        params["position"]["line"].as_u64()?,
        params["position"]["character"].as_u64()?,
    )?;
    let word = word_at(&doc.text, at)?;
    let markdown = if let Ok(nodes) = syntax::parse(&doc.text)
        && let Some((kind, node)) = find_def(&nodes, word)
    {
        format!("**{kind} {word}**\n\n```lisp\n{}\n```", signature(node))
    } else if let Ok(v) = advisor::doc(word) {
        let name = v["name"].as_str().unwrap_or(word);
        let usage = if v.get("usage").is_some() {
            &v["usage"]
        } else {
            &v
        };
        format!("**{name}**\n\n```lisp\n{}\n```", usage_text(usage))
    } else {
        return None;
    };
    Some(json!({"contents": {"kind": "markdown", "value": markdown}}))
}

fn completion(server: &Server, params: &Value) -> Value {
    let Some(uri) = params["textDocument"]["uri"].as_str() else {
        return json!([]);
    };
    let Some(doc) = server.docs.get(uri) else {
        return json!([]);
    };
    let Some(at) = byte_at(
        &doc.text,
        params["position"]["line"].as_u64().unwrap_or(0),
        params["position"]["character"].as_u64().unwrap_or(0),
    ) else {
        return json!([]);
    };
    let prefix = prefix_at(&doc.text, at);
    let spec = advisor::spec();
    let mut items = Vec::new();
    let mut seen = HashSet::default();
    let mut add = |name: &str, kind: i32| {
        if name.starts_with(prefix) && seen.insert(name.to_owned()) {
            items.push(json!({"label": name, "kind": kind}));
        }
    };
    if let Some(forms) = spec["forms"].as_object() {
        for name in forms.keys() {
            add(name, 14);
        }
    }
    if let Some(groups) = spec["operators"].as_object() {
        for (_, group) in groups.iter() {
            if let Some(names) = group["names"].as_array() {
                for name in names.iter().filter_map(|n| n.as_str()) {
                    add(name, 14);
                }
            }
            if let Some(fields) = group.as_object() {
                for name in fields.keys() {
                    if !matches!(name, "names" | "usage") {
                        add(name, 14);
                    }
                }
            }
        }
    }
    if let Some(modules) = spec["modules"].as_object() {
        for name in modules.keys() {
            add(name, 14);
        }
    }
    if let Ok(nodes) = syntax::parse(&doc.text) {
        for n in &nodes {
            if let Some((_, name)) = def(n) {
                add(name, 3);
            }
        }
    }
    Value::Array(items)
}

fn definition(server: &Server, params: &Value) -> Option<Value> {
    let uri = params["textDocument"]["uri"].as_str()?;
    let doc = server.docs.get(uri)?;
    let at = byte_at(
        &doc.text,
        params["position"]["line"].as_u64()?,
        params["position"]["character"].as_u64()?,
    )?;
    let word = word_at(&doc.text, at)?;
    let nodes = syntax::parse(&doc.text).ok()?;
    let (_, node) = find_def(&nodes, word)?;
    let (sl, sc) = pos(&doc.text, node.span.start as usize);
    let (el, ec) = pos(&doc.text, node.span.end as usize);
    Some(json!({
        "uri": uri,
        "range": {"start": {"line": sl, "character": sc}, "end": {"line": el, "character": ec}}
    }))
}

pub fn serve() -> Result<i32> {
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    let mut server = Server::default();
    loop {
        let Ok(Some(body)) = read_message(&mut input) else {
            return Ok(0);
        };
        let Ok(text) = std::str::from_utf8(&body) else {
            if send_error(&mut out, &Value::Null, -32700, "Parse error").is_err() {
                return Ok(0);
            }
            continue;
        };
        let Ok(req) = json::parse(text) else {
            if send_error(&mut out, &Value::Null, -32700, "Parse error").is_err() {
                return Ok(0);
            }
            continue;
        };
        let id = req.get("id");
        let method = req["method"].as_str().unwrap_or("");
        let params = &req["params"];
        if method.is_empty() {
            if let Some(id) = id
                && send_error(&mut out, id, -32600, "Invalid Request").is_err()
            {
                return Ok(0);
            }
            continue;
        }
        macro_rules! reply {
            ($value:expr) => {
                if let Some(id) = id
                    && send_result(&mut out, id, $value).is_err()
                {
                    return Ok(0);
                }
            };
        }
        match method {
            "initialize" => {
                server.capabilities = params["capabilities"].clone();
                reply!(json!({
                    "capabilities": {
                        "textDocumentSync": 1,
                        "hoverProvider": true,
                        "completionProvider": {},
                        "definitionProvider": true
                    },
                    "serverInfo": {"name": "larp", "version": env!("CARGO_PKG_VERSION")}
                }));
            }
            "initialized" => {}
            "shutdown" => {
                server.shutdown = true;
                reply!(Value::Null);
            }
            "exit" => return Ok(if server.shutdown { 0 } else { 1 }),
            "textDocument/didOpen" => {
                let td = &params["textDocument"];
                if let (Some(uri), Some(text)) = (td["uri"].as_str(), td["text"].as_str()) {
                    let version = if td.get("version").is_some() {
                        td["version"].clone()
                    } else {
                        json!(0)
                    };
                    server.docs.insert(
                        uri.to_owned(),
                        Doc {
                            text: text.to_owned(),
                            version,
                        },
                    );
                    check(&server, &mut out, uri);
                }
            }
            "textDocument/didChange" => {
                let td = &params["textDocument"];
                if let Some(uri) = td["uri"].as_str() {
                    if let Some(doc) = server.docs.get_mut(uri) {
                        if td.get("version").is_some() {
                            doc.version = td["version"].clone();
                        }
                        if let Some(changes) = params["contentChanges"].as_array()
                            && let Some(text) = changes.last().and_then(|c| c["text"].as_str())
                        {
                            doc.text = text.to_owned();
                        }
                    }
                    check(&server, &mut out, uri);
                }
            }
            "textDocument/didSave" => {
                let td = &params["textDocument"];
                if let Some(uri) = td["uri"].as_str() {
                    if let Some(doc) = server.docs.get_mut(uri) {
                        if td.get("version").is_some() {
                            doc.version = td["version"].clone();
                        }
                        if let Some(text) = params["text"].as_str() {
                            doc.text = text.to_owned();
                        }
                    }
                    check(&server, &mut out, uri);
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params["textDocument"]["uri"].as_str() {
                    server.docs.remove(uri);
                    let params = json!({"uri": uri, "diagnostics": []});
                    let _ = send(
                        &mut out,
                        &json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":params}),
                    );
                }
            }
            "textDocument/hover" => {
                let value = hover(&server, params).unwrap_or(Value::Null);
                reply!(value);
            }
            "textDocument/completion" => reply!(completion(&server, params)),
            "textDocument/definition" => {
                let value = definition(&server, params).unwrap_or(Value::Null);
                reply!(value);
            }
            _ => {
                if let Some(id) = id
                    && send_error(&mut out, id, -32601, "Method not found").is_err()
                {
                    return Ok(0);
                }
            }
        }
    }
}
