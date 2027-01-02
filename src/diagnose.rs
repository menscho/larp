//! Turn a checker error into advice: usage, a likely name, a verified repair.
use crate::{
    advisor::spec,
    json::{Value, json},
    program,
    syntax::{self, Diagnostic, Form, Node},
    types::*,
};

/// Common names from other languages and what they are called here.
const ALIASES: &[(&str, &str)] = &[
    ("=", "=="),
    ("eq", "=="),
    ("eq?", "=="),
    ("equal", "=="),
    ("!==", "!="),
    ("not=", "!="),
    ("/=", "!="),
    ("mod", "%"),
    ("rem", "%"),
    ("modulo", "%"),
    ("div", "/"),
    ("quot", "/"),
    ("xor", "^"),
    ("shl", "<<"),
    ("shr", ">>"),
    ("&&", "and"),
    ("||", "or"),
    ("!", "not"),
    ("inc", "+="),
    ("inc!", "+="),
    ("set!", "set"),
    ("setq", "set"),
    ("assign", "set"),
    ("begin", "do"),
    ("progn", "do"),
    ("block", "do"),
    ("when", "if"),
    ("switch", "cond"),
    ("case", "cond"),
    ("elif", "cond"),
    ("println", "print"),
    ("println!", "print"),
    ("printf", "print"),
    ("echo", "print"),
    ("puts", "print"),
    ("display", "print"),
    ("eprintln", "eprint"),
    ("eprintln!", "eprint"),
    ("length", "len"),
    ("strlen", "len"),
    ("size", "len"),
    ("array", "buf"),
    ("vec", "buf"),
    ("buffer", "buf"),
    ("alloc", "buf"),
    ("push_back", "push"),
    ("pop_back", "pop"),
    ("extend", "append"),
    ("clear_list", "clear"),
    ("map", "dict"),
    ("hashmap", "dict"),
    ("hash_map", "dict"),
    ("hash", "dict"),
    ("table", "dict"),
    ("intern", "slot"),
    ("insert", "slot"),
    ("lookup", "find"),
    ("contains", "find"),
    ("contains_key", "find"),
    ("split", "part"),
    ("field_at", "part"),
    ("substr", "slice"),
    ("substring", "slice"),
    ("nth", "get"),
    ("aref", "get"),
    ("at", "get"),
    ("store", "put"),
    ("aset", "put"),
    ("memcpy", "copy"),
    ("memset", "map"),
    ("strcmp", "text_eq"),
    ("streq", "text_eq"),
    ("equals", "text_eq"),
    ("atoi", "parse"),
    ("parse_int", "parse"),
    ("parse_float", "parse"),
    ("to_int", "parse"),
    ("to_float", "parse"),
    ("loop", "while"),
    ("foreach", "for"),
    ("range", "for"),
    ("enumerate", "for"),
    ("define", "let"),
    ("def", "let"),
    ("const", "let"),
    ("defun", "fn"),
    ("defn", "fn"),
    ("func", "fn"),
    ("function", "fn"),
    ("popcount", "popcnt"),
    ("sqrtf", "sqrt"),
    ("ret", "return"),
    ("quit", "exit"),
    ("readline", "lines"),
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
fn nearest<'a>(name: &str, all: impl Iterator<Item = &'a str>) -> Option<&'a str> {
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
            "let" | "var" | "buf" | "list" | "dict" | "for" | "sum" | "count" | "for_u64"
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
    crate::advisor::operator(&spec, op).map(|(_, text)| text)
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
        "E_FN" | "E_BUFFER" => {
            if e.code == "E_BUFFER" {
                (a, b, similar?.into())
            } else if let Some(name) = src
                .get(a + text.find(|c: char| c != '(' && !c.is_whitespace())?..)
                .and_then(|s| {
                    s.split(|c: char| c.is_whitespace() || "();\"".contains(c))
                        .next()
                })
                && !name.starts_with('_')
                && let Some(module) = crate::modules::offers(name)
            {
                let at = src.len() - src.trim_start_matches('\u{feff}').len();
                let nl = if src.contains("\r\n") { "\r\n" } else { "\n" };
                (at, at, format!("(import \"{module}\"){nl}"))
            } else {
                let head = a + text.find(|c: char| c != '(' && !c.is_whitespace())?;
                let end = src[head..].find(|c: char| c.is_whitespace() || "();\"".contains(c))?;
                (head, head + end, similar?.into())
            }
        }
        "E_NAME" => (a, b, similar?.into()),
        "E_TYPE" => {
            if let Some(rest) = e.message.split(", convert with (").nth(1)
                && let Some(ty) = rest.split_whitespace().next()
                && !text.is_empty()
            {
                let to = Ty::parse(ty)?;
                let from = Ty::parse(e.message.split("found ").nth(1)?.split(',').next()?)?;
                if matches!((from, to), (Ty::I(_), Ty::U(_)))
                    || from.bits() > to.bits()
                    || from.float() && !to.float()
                    || from.integer() && to.float() && from.bits() >= to.bits()
                {
                    return None;
                }
                (a, b, format!("({ty} {text})"))
            } else {
                return None;
            }
        }
        _ => return None,
    })
}

pub fn count(e: &Diagnostic) -> usize {
    1 + e.more.len()
}

fn advise(e: &Diagnostic, src: &str, nodes: Option<&[Node]>, total: usize) -> Value {
    let mut diag = e.json(src);
    let at = nodes.and_then(|n| around(n, e.span.start, e.span.end));
    let op = at.and_then(|n| n.call().ok()).map(|c| c.0);
    let mut guess = None;
    match (e.code, nodes, op) {
        ("E_ARITY" | "E_LIST", Some(nodes), Some(op)) => {
            let module = || {
                let all = crate::modules::library(nodes, crate::driver::linux_x64("host")).ok()?;
                all.iter().find_map(|m| signature(&m.1, op))
            };
            let own = signature(nodes, op).or_else(module);
            if let Some(text) = own.or_else(|| usage(op)) {
                diag["usage"] = json!(text);
            }
        }
        ("E_FN", Some(nodes), Some(op)) => {
            if matches!(op, "buf" | "list" | "dict") {
                diag["usage"] = json!(
                    "declare buffers, lists and dicts as statements: (buf NAME TYPE SIZE), (list NAME TYPE), (dict NAME)"
                );
            } else {
                guess = similar(nodes, e, op);
            }
        }
        ("E_TYPE", Some(_), _) if e.message.starts_with("expected void, found ") => {
            diag["usage"] = json!(
                "wrap an ignored value with (let _ EXPR), or omit the dummy else branch of (if cond body)"
            );
        }
        ("E_BUFFER", Some(nodes), _) => {
            let name = src.get(e.span.start as usize..e.span.end as usize);
            guess = name.and_then(|name| similar(nodes, e, name));
        }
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
        _ => {}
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
            if e.code == "E_TYPE" && e.message.contains("only after checking") {
                diag["fix"]["requires_review"] = json!(true);
            }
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

/// A type error that names the conversion, when there is one.
#[cold]
#[inline(never)]
pub fn mismatch(expected: Ty, found: Ty) -> String {
    let mut text = format!("expected {expected}, found {found}");
    if expected.numeric() && (found.numeric() || found == Ty::Bool) {
        text.push_str(&format!(", convert with ({expected} VALUE)"));
        if found != Ty::Bool
            && (found.bits() > expected.bits()
                || matches!(
                    (found, expected),
                    (Ty::I(_), Ty::U(_)) | (Ty::U(_), Ty::I(_))
                )
                || found.float() != expected.float())
        {
            text.push_str(" only after checking sign, range and precision");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_conversion_fix_and_list_typo() {
        let src = "(fn f ((x u64)) i64 x)";
        let nodes = syntax::parse(src).unwrap();
        let err = program::compile(&nodes, program::Goal::Validate, None, None)
            .err()
            .unwrap();
        let diags = all(&err, src);
        assert_eq!(diags[0]["fix"]["replacement"].as_str(), Some("(i64 x)"));
        assert_eq!(diags[0]["fix"]["requires_review"].as_bool(), Some(true));

        let src2 = "(list items u64) (push itemz 1)";
        let nodes2 = syntax::parse(src2).unwrap();
        let err2 = program::compile(&nodes2, program::Goal::Validate, None, None)
            .err()
            .unwrap();
        let diags2 = all(&err2, src2);
        assert_eq!(diags2[0]["similar"].as_str(), Some("items"));

        let src3 = "(print (time_ms))";
        let nodes3 = syntax::parse(src3).unwrap();
        let err3 = program::compile(&nodes3, program::Goal::Validate, None, None)
            .err()
            .unwrap();
        let diags3 = all(&err3, src3);
        assert_eq!(
            diags3[0]["fix"]["replacement"].as_str(),
            Some("(import \"std/time\")\n")
        );

        assert!(!ALIASES.iter().any(|&(k, _)| k == "match"));
    }
}
