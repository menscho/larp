//! Short forms written out before anything checks them:
//!   (get b i f)        (field (get b i) f)
//!   (put b i f v)      (set (field (get b i) f) v)
//!   (match x (a ...))  (cond ((== x a) ...))
//!   (let x u64 5)      (let x (u64 5))
use crate::{
    syntax::{Form, Node, Result, Span},
    types::Ty,
};

/// Ends a `match` without `else`. Only valid if the clauses cover the type.
pub const COVERED: &str = "match ";
/// Names for values that a `match` evaluates once, one for each nesting depth.
const NAMES: &str = "match____________________________________________________________________";

/// The forms with every short one written out, or nothing if there is none.
pub fn expand<'a>(nodes: &[Node<'a>]) -> Result<Option<Vec<Node<'a>>>> {
    let owned = |n: &Node| matches!(n.call(), Ok(("fn", [id, ..])) if id.is("match"));
    let matches = !nodes.iter().any(owned);
    if !nodes.iter().any(|n| short(n, matches)) {
        return Ok(None);
    }
    nodes
        .iter()
        .map(|n| long(n, matches, 6))
        .collect::<Result<_>>()
        .map(Some)
}

fn short(n: &Node, matches: bool) -> bool {
    let Form::List(items) = &n.form else {
        return false;
    };
    match n.call() {
        Ok(("get", [_, _, _, ..]) | ("put", [_, _, _, _, ..])) => true,
        Ok(("match", _)) if matches => true,
        Ok(("let" | "var", [_, t, _])) if type_name(t) => true,
        _ => items.iter().any(|n| short(n, matches)),
    }
}

/// A scalar type name in a typed declaration.
fn type_name(n: &Node) -> bool {
    n.atom().is_ok_and(|s| Ty::parse(s).is_some())
}

/// Whether a form is the value that `match` keeps for its clauses.
pub fn kept(n: &Node) -> bool {
    matches!(n.call(), Ok(("let", [id, _])) if id.atom().is_ok_and(|s| NAMES.starts_with(s)))
}

fn atom(s: &str, span: Span) -> Node<'_> {
    Node {
        form: Form::Atom(s),
        span,
    }
}
fn list<'a>(items: impl IntoIterator<Item = Node<'a>>, span: Span) -> Node<'a> {
    Node {
        form: Form::List(items.into_iter().collect()),
        span,
    }
}
fn copy<'a>(n: &Node<'a>) -> Node<'a> {
    let form = match &n.form {
        Form::Atom(s) => Form::Atom(s),
        Form::Text(s) => Form::Text(s.clone()),
        Form::List(v) => Form::List(v.iter().map(copy).collect()),
    };
    Node { form, span: n.span }
}

fn long<'a>(n: &Node<'a>, matches: bool, depth: usize) -> Result<Node<'a>> {
    let Form::List(items) = &n.form else {
        return Ok(copy(n));
    };
    let items = |depth| {
        items
            .iter()
            .map(move |n| long(n, matches, depth))
            .collect::<Result<Vec<_>>>()
    };
    let element = |parts: Vec<Node<'a>>| {
        let mut parts = parts.into_iter();
        let element = list(parts.by_ref().take(3), n.span);
        parts.fold(element, |of, key| {
            list([atom("field", n.span), of, key], n.span)
        })
    };
    Ok(match n.call() {
        Ok(("get", [_, _, _, ..])) => element(items(depth)?),
        Ok(("put", [_, _, _, _, ..])) => {
            let mut parts = items(depth)?;
            let value = parts.pop().unwrap();
            parts[0] = atom("get", n.span);
            list([atom("set", n.span), element(parts), value], n.span)
        }
        Ok((op, [_, t, _])) if matches!(op, "let" | "var") && type_name(t) => {
            let mut parts = items(depth)?;
            parts.remove(0);
            let init = parts.pop().unwrap();
            let ty = parts.pop().unwrap();
            let id = parts.pop().unwrap();
            let at = init.span;
            let cast = list([ty, init], at);
            let head = if op == "let" { "let" } else { "var" };
            list([atom(head, n.span), id, cast], n.span)
        }
        Ok(("match", args)) if matches => {
            let usage = || {
                n.span.err(
                    "E_ARITY",
                    "use (match value (case body...) ((case case) body...) ... (else body...))",
                )
            };
            if args.len() < 2 || depth == NAMES.len() {
                return Err(usage());
            }
            let mut parts = items(depth + 1)?.into_iter().skip(1);
            let value = parts.next().unwrap();
            let simple = matches!(value.form, Form::Atom(_));
            let name = if simple {
                copy(&value)
            } else {
                atom(&NAMES[..depth], n.span)
            };
            let (mut clauses, mut cases) = (
                vec![atom("cond", n.span)],
                vec![atom(COVERED, n.span), copy(&name)],
            );
            let mut open = true;
            for clause in parts {
                let span = clause.span;
                let Form::List(body) = clause.form else {
                    return Err(span.err("E_ARITY", "expected (case body...)"));
                };
                let mut body = body.into_iter();
                let (Some(head), true) = (body.next(), open) else {
                    return Err(usage());
                };
                open = !head.is("else");
                let same = |case: &Node<'a>| {
                    list([atom("==", case.span), copy(&name), copy(case)], case.span)
                };
                let many = match &head.form {
                    Form::List(many) => many,
                    _ => std::slice::from_ref(&head),
                };
                cases.extend(many.iter().map(copy));
                let test = match many {
                    _ if !open => copy(&head),
                    [] => return Err(head.span.err("E_ARITY", "expected a case before the body")),
                    [one] => same(one),
                    _ => list(
                        std::iter::once(atom("or", head.span)).chain(many.iter().map(same)),
                        head.span,
                    ),
                };
                clauses.push(list(std::iter::once(test).chain(body), span));
            }
            if open {
                clauses.push(list([atom("else", n.span), list(cases, n.span)], n.span));
            }
            let all = list(clauses, n.span);
            if simple {
                return Ok(all);
            }
            let keep = list([atom("let", n.span), name, value], n.span);
            list([atom("do", n.span), keep, all], n.span)
        }
        _ => list(items(depth)?, n.span),
    })
}
