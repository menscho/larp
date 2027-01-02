//! Turn a checker error into advice: usage, a likely name, a verified repair.
use crate::{
    advisor::spec,
    json::{Value, json},
    modules, program,
    syntax::{self, Diagnostic, Form, Node},
    types::*,
};

/// Common names from other languages and what they are called here.
const ALIASES: &[(&str, &str)] = &[
    ("=", "=="),
    ("===", "=="),
    ("eq", "=="),
    ("eq?", "=="),
    ("equal", "=="),
    ("!==", "!="),
    ("not=", "!="),
    ("/=", "!="),
    ("<>", "!="),
    ("~=", "!="),
    ("mod", "%"),
    ("rem", "%"),
    ("modulo", "%"),
    ("div", "/"),
    ("quot", "/"),
    ("xor", "^"),
    ("bxor", "^"),
    ("shl", "<<"),
    ("lshift", "<<"),
    ("shr", ">>"),
    ("rshift", ">>"),
    ("band", "&"),
    ("bor", "|"),
    ("bnot", "bitnot"),
    ("~", "bitnot"),
    ("&&", "and"),
    ("||", "or"),
    ("andalso", "and"),
    ("orelse", "or"),
    ("!", "not"),
    ("inc", "+="),
    ("inc!", "+="),
    ("dec", "-="),
    ("dec!", "-="),
    ("set!", "set"),
    ("setq", "set"),
    ("assign", "set"),
    ("begin", "do"),
    ("progn", "do"),
    ("block", "do"),
    ("when", "if"),
    ("unless", "if"),
    ("switch", "cond"),
    ("case", "cond"),
    ("elif", "cond"),
    ("println", "print"),
    ("println!", "print"),
    ("print!", "print"),
    ("printf", "print"),
    ("sprintf", "print"),
    ("fmt", "print"),
    ("dbg", "print"),
    ("dbg!", "print"),
    ("echo", "print"),
    ("puts", "print"),
    ("display", "print"),
    ("eprintln", "eprint"),
    ("eprintln!", "eprint"),
    ("eprintf", "eprint"),
    ("length", "len"),
    ("strlen", "len"),
    ("sizeof", "len"),
    ("size_of", "len"),
    ("byte_len", "len"),
    ("size", "len"),
    ("len_of", "len"),
    ("length_of", "len"),
    ("array_len", "len"),
    ("array", "buf"),
    ("vec", "buf"),
    ("buffer", "buf"),
    ("alloc", "buf"),
    ("malloc", "buf"),
    ("calloc", "buf"),
    ("map", "dict"),
    ("hashmap", "dict"),
    ("hash_map", "dict"),
    ("hash", "dict"),
    ("table", "dict"),
    ("intern", "slot"),
    ("insert", "slot"),
    ("get_or_insert", "slot"),
    ("entry", "slot"),
    ("lookup", "find"),
    ("contains", "find"),
    ("contains_key", "find"),
    ("has_key", "find"),
    ("key_exists", "find"),
    ("split", "part"),
    ("field_at", "part"),
    ("substring", "slice"),
    ("substr", "slice"),
    ("slice_from", "slice"),
    ("slice_of", "slice"),
    ("nth", "get"),
    ("aref", "get"),
    ("at", "get"),
    ("get_at", "get"),
    ("char_at", "get"),
    ("store", "put"),
    ("aset", "put"),
    ("put_at", "put"),
    ("insert_at", "put"),
    ("push_back", "push"),
    ("pop_back", "pop"),
    ("remove_at", "pop"),
    ("remove", "pop"),
    ("swap_values", "set"),
    ("swap", "set"),
    ("clear_list", "clear"),
    ("append_all", "append"),
    ("extend", "append"),
    ("push_str", "append"),
    ("concat", "append"),
    ("realloc", "resize"),
    ("memcpy", "copy"),
    ("memmove", "copy"),
    ("memset", "map"),
    ("index_of", "find_eq"),
    ("find_index", "find_eq"),
    ("position", "find_eq"),
    ("starts_with", "text_starts"),
    ("startswith", "text_starts"),
    ("ends_with", "text_ends"),
    ("endswith", "text_ends"),
    ("contains_str", "text_has"),
    ("trim", "text_trim"),
    ("strip", "text_trim"),
    ("to_lower", "text_lower"),
    ("lowercase", "text_lower"),
    ("to_upper", "text_upper"),
    ("uppercase", "text_upper"),
    ("equals", "text_eq"),
    ("strcmp", "text_eq"),
    ("streq", "text_eq"),
    ("parse_int", "parse"),
    ("parseInt", "parse"),
    ("parse_float", "parse"),
    ("parseFloat", "parse"),
    ("atoi", "parse"),
    ("atof", "parse"),
    ("to_int", "i64"),
    ("to_i64", "i64"),
    ("to_u64", "u64"),
    ("to_u32", "u32"),
    ("to_i32", "i32"),
    ("to_float", "f64"),
    ("to_f64", "f64"),
    ("expect", "unwrap"),
    ("expect_err", "error"),
    ("unwrap_err", "error"),
    ("Some", "ok"),
    ("Ok", "ok"),
    ("None", "err"),
    ("Err", "err"),
    ("is_some", "is_ok"),
    ("is_none", "is_err"),
    ("loop", "while"),
    ("repeat", "while"),
    ("foreach", "for"),
    ("range", "for"),
    ("enumerate", "for"),
    ("define", "let"),
    ("def", "let"),
    ("const", "let"),
    ("mutable", "var"),
    ("mut", "var"),
    ("defun", "fn"),
    ("defn", "fn"),
    ("func", "fn"),
    ("function", "fn"),
    ("popcount", "popcnt"),
    ("sqrtf", "sqrt"),
    ("ret", "return"),
    ("quit", "exit"),
    ("panic", "exit"),
    ("panic!", "exit"),
    ("abort", "exit"),
    ("assert!", "assert"),
    ("assert_eq!", "assert_eq"),
    ("assert_ne!", "assert_ne"),
    ("readline", "lines"),
    ("read_line", "lines"),
    ("read_file", "file_read"),
    ("write_file", "file_write"),
    ("sleep", "time_sleep"),
    ("random", "random_bytes"),
    ("argv", "arg"),
    ("argc", "arg_count"),
    ("int", "i64"),
    ("uint", "u64"),
    ("usize", "u64"),
    ("isize", "i64"),
    ("byte", "u8"),
    ("char", "u8"),
    ("chr", "u8"),
    ("ord", "u8"),
    ("str", "u8"),
    ("string", "u8"),
    ("float", "f64"),
    ("double", "f64"),
    ("boolean", "bool"),
    ("++", "+="),
    ("--", "-="),
    ("//", "/"),
];

/// Edits to turn one name into the other, counting a swap of neighbors once.
fn distance(a: &str, b: &str) -> usize {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len().abs_diff(b.len()) > 3 {
        return usize::MAX;
    }
    let mut rows = [
        vec![0; b.len() + 1],
        (0..=b.len()).collect(),
        vec![0; b.len() + 1],
    ];
    for i in 1..=a.len() {
        rows[2][0] = i;
        for j in 1..=b.len() {
            let same = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (rows[1][j - 1] + same)
                .min(rows[1][j] + 1)
                .min(rows[2][j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(rows[0][j - 2] + 1);
            }
            rows[2][j] = v;
        }
        rows.rotate_left(1);
    }
    rows[1][b.len()]
}

/// The one candidate that is clearly closest.
pub fn nearest<'a>(name: &str, all: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let limit = match name.len() {
        0..=2 => return None,
        3..=5 => 1,
        6..=9 => 2,
        _ => 3,
    };
    let (mut best, mut found) = (limit + 1, None);
    for c in all {
        let d = distance(name, c);
        if d < best {
            (best, found) = (d, Some(c));
        } else if d == best && found != Some(c) {
            found = None;
        }
    }
    found.filter(|c| *c != name)
}

/// The closest topic of the contract, for an unknown `larp doc` name.
pub fn topic(name: &str) -> Option<String> {
    let spec = spec();
    let mut all = Vec::new();
    if let Some(map) = spec.as_object() {
        all.extend(map.keys());
    }
    for section in ["forms", "effects", "modules", "operators"] {
        if let Some(map) = spec[section].as_object() {
            all.extend(map.keys());
            if section == "operators" {
                for ops in map.iter().map(|(_, v)| v) {
                    if let Some(names) = ops["names"].as_array() {
                        all.extend(names.iter().filter_map(|n| n.as_str()));
                    }
                    if let Some(entries) = ops.as_object() {
                        all.extend(entries.keys().filter(|k| !matches!(*k, "names" | "usage")));
                    }
                }
            }
        }
    }
    nearest(name, all.into_iter()).map(str::to_owned)
}

/// The innermost form around a position, with an operator name.
fn around<'a>(nodes: &'a [Node<'a>], start: u32, end: u32) -> Option<&'a Node<'a>> {
    for n in nodes {
        if n.span.start <= start
            && end <= n.span.end
            && let Form::List(items) = &n.form
        {
            let inner = around(items, start, end);
            return inner.or_else(|| n.call().is_ok().then_some(n));
        }
    }
    None
}

/// The declared names inside a form: parameters, bindings and loop items.
fn names<'a>(n: &'a Node<'a>, out: &mut Vec<&'a str>) {
    let Form::List(items) = &n.form else { return };
    if let Ok((op, args)) = n.call() {
        let binds = matches!(
            op,
            "let" | "var" | "buf" | "dict" | "for" | "sum" | "count" | "for_u64"
        );
        let id = match (op, args) {
            ("map", [_, _, id, ..]) => Some(id),
            _ if binds => args.first(),
            _ => None,
        };
        out.extend(id.and_then(|id| id.name().ok()));
        if let ("fn", [_, params, ..]) = (op, args)
            && let Form::List(params) = &params.form
        {
            for p in params.iter().filter_map(|p| p.list().ok()?.first()) {
                out.extend(p.name().ok());
            }
        }
    }
    for n in items.iter() {
        names(n, out);
    }
}

/// The name, parameters and result of each function, also in libraries.
fn heads<'a>(nodes: &'a [Node<'a>]) -> impl Iterator<Item = [&'a Node<'a>; 3]> {
    nodes.iter().flat_map(|n| {
        let all = match n.call() {
            Ok(("fn", _)) => std::slice::from_ref(n),
            Ok(("extern", functions)) => functions,
            _ => &[],
        };
        all.iter().filter_map(|f| match f.list().ok()? {
            [head, id, params, ret, ..] if head.is("fn") => Some([id, params, ret]),
            [id, params, ret] | [id, _, params, ret] => Some([id, params, ret]),
            _ => None,
        })
    })
}

fn signature(nodes: &[Node], op: &str) -> Option<String> {
    let [_, params, ret] = heads(nodes).find(|f| f[0].is(op))?;
    let mut text = format!("({op}");
    for p in params.list().ok()?.iter() {
        text.push(' ');
        p.compact(&mut text);
    }
    text.push_str(") -> ");
    ret.compact(&mut text);
    Some(text)
}

fn usage(op: &str) -> Option<String> {
    let spec = spec();
    if let Some(text) = spec["forms"][op].as_str() {
        return Some(text.into());
    }
    let groups = spec["operators"].as_object()?;
    groups.iter().find_map(|(_, group)| {
        let text = match group.get(op) {
            Some(text) => text,
            None if group["names"].as_array()?.iter().any(|n| n == op) => &group["usage"],
            None => return None,
        };
        Some(text.as_str()?.replace("OP", op))
    })
}

/// Another name for the text at the error, if one is clearly meant.
fn similar(nodes: &[Node], e: &Diagnostic, name: &str) -> Option<String> {
    let functions = heads(nodes).filter_map(|f| f[0].name().ok());
    if e.code == "E_FN" {
        let record = nodes
            .iter()
            .any(|n| matches!(n.call(), Ok(("struct", [id, ..])) if id.is(name)));
        if record {
            return Some(format!("new {name}"));
        }
        let alias = ALIASES.iter().find(|a| a.0 == name).map(|a| a.1);
        let spec = spec();
        let forms = spec["forms"].as_object()?.keys();
        let types = [
            "bool", "u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64", "f32", "f64",
        ];
        let all = functions.chain(forms).chain(types);
        return alias.or_else(|| nearest(name, all)).map(Into::into);
    }
    let mut known = Vec::new();
    for n in nodes {
        let script = !matches!(n.call(), Ok(("fn" | "test", _)));
        if script || (n.span.start <= e.span.start && e.span.end <= n.span.end) {
            names(n, &mut known);
        }
    }
    nearest(name, known.into_iter()).map(Into::into)
}

/// Where a repair would go. The caller verifies it by compiling.
fn repair(
    e: &Diagnostic,
    src: &str,
    nodes: Option<&[Node]>,
    similar: Option<&str>,
) -> Option<(usize, usize, String)> {
    let (a, b) = (e.span.start as usize, e.span.end as usize);
    let text = src.get(a..b)?;
    Some(match e.code {
        "E_PAREN" if e.message.starts_with("missing") => (src.len(), src.len(), "\n)".into()),
        "E_PAREN" => (a, b, String::new()),
        "E_MUT" => {
            fn binding(nodes: &[Node], id: &str, at: u32) -> Option<u32> {
                for n in nodes {
                    if let Ok(("let", [key, _])) = n.call()
                        && key.is(id)
                        && key.span.start < at
                    {
                        return Some(n.list().ok()?[0].span.start);
                    }
                    if let Form::List(v) = &n.form
                        && let Some(i) = binding(v, id, at)
                    {
                        return Some(i);
                    }
                }
                None
            }
            let start = binding(nodes?, text, e.span.start)? as usize;
            (start, start + 3, "var".into())
        }
        "E_FN" => {
            // The span covers the whole call.
            let head = a + text.find(|c: char| c != '(' && !c.is_whitespace())?;
            let end = src[head..].find(|c: char| c.is_whitespace() || "();\"".contains(c))?;
            (head, head + end, similar?.into())
        }
        "E_NAME" => (a, b, similar?.into()),
        _ => return None,
    })
}

pub fn count(e: &Diagnostic) -> usize {
    1 + e.more.len()
}

/// What a checker error means and how to fix it, when the code allows.
fn hint(e: &Diagnostic, usage: Option<&str>) -> Option<String> {
    let message = e.message.as_str();
    Some(match e.code {
        "E_MUT" => "change let to var".into(),
        "E_ALIAS" => {
            "a writable argument must be the sole reference; pass a different buffer".into()
        }
        "E_EFFECT" => "add the effect to the signature or split the function".into(),
        "E_ARITY" | "E_LIST" => match usage {
            Some(text) => text.into(),
            None if message.starts_with("use ") => message.into(),
            None => return None,
        },
        "E_TYPE" => {
            let (_, rest) = message.split_once(", convert with ")?;
            format!("convert with {rest}")
        }
        "E_FIELD" => "check the field name".into(),
        "E_DUP" => "rename one".into(),
        "E_UNUSED" => "remove or use the value".into(),
        "E_BRANCH" => "add an else".into(),
        "E_MAIN" => "top-level statements or main only".into(),
        "E_IMPORT" => "expected a relative .larp path".into(),
        "E_NAME" if message.starts_with("unknown field") => "check the field name".into(),
        _ => return None,
    })
}

fn advise(e: &Diagnostic, src: &str, nodes: Option<&[Node]>, total: usize) -> Value {
    let mut diag = e.json(src);
    let at = nodes.and_then(|n| around(n, e.span.start, e.span.end));
    let op = at.and_then(|n| n.call().ok()).map(|c| c.0);
    let mut guess = None;
    match (e.code, nodes, op) {
        ("E_ARITY" | "E_LIST", Some(nodes), Some(op)) => {
            let module = || {
                let all = crate::modules::library(nodes).ok()?;
                all.iter().find_map(|m| signature(&m.1, op))
            };
            let own = signature(nodes, op).or_else(module);
            if let Some(text) = own.or_else(|| usage(op)) {
                diag["usage"] = json!(text);
            }
        }
        ("E_FN", Some(nodes), Some(op)) => guess = similar(nodes, e, op),
        ("E_NAME", Some(nodes), _) if e.message.starts_with("unknown binding") => {
            let name = src.get(e.span.start as usize..e.span.end as usize);
            let outer = |n: &Node| {
                matches!(n.call(), Ok(("let" | "var" | "buf" | "dict", [id, ..]))
                    if id.span.end <= e.span.start && name.is_some_and(|name| id.is(name)))
            };
            if nodes.iter().any(outer) {
                diag["message"] = json!(format!(
                    "'{}' belongs to the top-level statements, pass it as a parameter",
                    name.unwrap_or_default()
                ));
            } else {
                guess = name.and_then(|name| similar(nodes, e, name));
            }
        }
        ("E_NAME", _, _) if e.message.starts_with("unknown topic") => {
            let name = e.message.split('\'').nth(1).unwrap_or("");
            if let Some(t) = topic(name) {
                diag["similar"] = json!(t);
                diag["hint"] = json!(format!("run larp doc {t}"));
            }
        }
        _ => {}
    }
    let usage_text = diag["usage"].as_str().map(str::to_owned);
    if let Some(text) = hint(e, usage_text.as_deref()) {
        diag["hint"] = json!(text);
    }
    let layout = (e.code == "E_PAREN")
        .then(|| syntax::misfit(src))
        .flatten()
        .and_then(|at| match e.message.starts_with("missing") {
            true => Some((at, at, ")".into())),
            false => (src.as_bytes()[at - 1] == b')').then(|| (at - 1, at, String::new())),
        });
    let last = repair(e, src, nodes, guess.as_deref());
    for (lo, hi, text) in layout.into_iter().chain(last) {
        let mut repaired = src.to_owned();
        repaired.replace_range(lo..hi, &text);
        let left = match syntax::parse(&repaired) {
            Ok(nodes) => program::compile(&nodes, program::Goal::Validate, None, None)
                .map_or_else(|e| count(&e), |_| 0),
            Err(_) => usize::MAX,
        };
        if left < total {
            diag["fix"] = json!({"start":lo,"end":hi,"replacement":text});
            break;
        }
    }
    if let Some(name) = guess {
        if let Some(text) = nodes
            .and_then(|n| signature(n, &name))
            .or_else(|| usage(&name))
            && e.code == "E_FN"
        {
            diag["usage"] = json!(text);
        }
        diag["similar"] = json!(name);
    }
    diag
}

/// Every reported error, the first one first.
pub fn all(e: &Diagnostic, src: &str) -> Vec<Value> {
    let nodes = syntax::parse(src).ok();
    let total = count(e);
    std::iter::once(e)
        .chain(&e.more)
        .map(|e| advise(e, src, nodes.as_deref(), total))
        .collect()
}

/// What a runtime trap means and how to avoid it, when that is not obvious
/// from the source line.
fn trap_hint(code: &str) -> Option<&'static str> {
    Some(match code {
        "R_ASSERT" => "an assert is false",
        "R_ASSERT_EQ" => "assert_eq found two values that differ; see the line",
        "R_ASSERT_NE" => "assert_ne found two values that are equal; see the line",
        "R_BOUNDS" => "the index is outside the buffer or slice; check (len b) and the index",
        "R_CAST" => "the number does not fit the type; check the range or use another cast",
        "R_DECIMAL" => "the input is not a number of this type; use (parse)",
        "R_DICT" => "the dict is full; give it a larger size, or (dict d) to grow",
        "R_DIV_OVERFLOW" => "i64::MIN / -1 does not fit; check the divisor",
        "R_LINE" => "the line is longer than the limit; (lines N) raises it",
        "R_LIST" => "the list is at its limit; (list name T limit) raises it",
        "R_MEMORY" => "the system has no memory left",
        "R_OUTPUT" => "stdout is over --max-output; (flush) or raise the limit",
        "R_OVERFLOW" => "+! -! *! overflow; + - * wrap, so use them when wrapping is fine",
        "R_RESULT" => "unwrap on a failed result, or error on a success",
        "R_SHIFT" => "the shift count is at least the bit width",
        "R_SQLITE" => "a SQLite call failed; check the statement and the path",
        "R_STACK" => "the recursion limit is reached; use a loop or pass a buffer",
        "R_TASK" => "a part used an effect or a buffer that parts may not use",
        "R_UI" => "an invalid window or control operation",
        "R_WORD" => "the word is longer than the limit; (words N) raises it",
        "R_ZERO" => "division or remainder by zero",
        _ => return None,
    })
}

/// The last runtime trap in the stderr of a program, as its code, source
/// position and line. The generator writes `CODE@[MODULE:]BYTE`; a module
/// places its byte in the text of that module, the rest in the entry.
pub fn trap(err: &[u8], source: &str) -> Option<Value> {
    let text = String::from_utf8_lossy(err);
    for row in text.lines().rev() {
        let Some((code, rest)) = row.split_once('@') else {
            continue;
        };
        if !code.starts_with("R_") {
            continue;
        }
        let (module, rest) = match rest.split_once(':') {
            Some((m, at)) => (Some(m), at),
            None => (None, rest),
        };
        let Ok(at) = rest.parse::<u32>() else {
            continue;
        };
        let (text, module) = match module {
            Some(m) => (modules::text(m), Some(m)),
            None => (source, None),
        };
        if at as usize > text.len() {
            continue;
        }
        let (row, column) = syntax::position(text, at as usize);
        let mut found = json!({"code":code,"start":at,"line":row,"column":column,
            "text":syntax::line(text, at as usize)});
        if let Some(hint) = trap_hint(code) {
            found["hint"] = json!(hint);
        }
        if let Some(m) = module {
            found["module"] = json!(m);
        }
        return Some(found);
    }
    None
}

/// A type error that names the conversion, when there is one.
#[cold]
#[inline(never)]
pub fn mismatch(expected: Ty, found: Ty) -> String {
    let mut text = format!("expected {expected}, found {found}");
    if expected.numeric() && (found.numeric() || found == Ty::Bool) {
        text.push_str(&format!(", convert with ({expected} VALUE)"));
    }
    text
}
