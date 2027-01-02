//! Apply the repairs that the checker validated, round by round.
use crate::{
    Options, diagnose, driver,
    json::{Value, json},
    program, syntax,
};
use std::fs;

const ROUNDS: usize = 10;

struct Edit {
    start: usize,
    end: usize,
    text: String,
}

struct Change {
    line: usize,
    column: usize,
    old: String,
    new: String,
}

/// One edit from a diagnostic, when it still fits the source.
fn edit(src: &str, d: &Value) -> Option<Edit> {
    let f = d.get("fix")?;
    let start = f.get("start")?.as_u64()? as usize;
    let end = f.get("end")?.as_u64()? as usize;
    let text = f.get("replacement")?.as_str()?.to_owned();
    if start > end
        || end > src.len()
        || !src.is_char_boundary(start)
        || !src.is_char_boundary(end)
        || src[start..end] == text
    {
        return None;
    }
    Some(Edit { start, end, text })
}

/// The diagnostics of one check, with the checked program when it passes.
fn status(src: &str, opt: &Options) -> (Vec<Value>, Option<program::Program>) {
    let nodes = match syntax::parse(src) {
        Ok(nodes) => nodes,
        Err(e) => return (diagnose::all(&e, src), None),
    };
    match program::compile(&nodes, program::Goal::Check, opt.budget, opt.storage) {
        Ok(p) => (Vec::new(), Some(p)),
        Err(e) => (diagnose::all(&e, src), None),
    }
}

fn visible(text: &str) -> String {
    text.replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn changes_text(file: &str, changes: &[Change]) -> String {
    let mut out = String::new();
    for c in changes {
        out.push_str(&format!(
            "{file}:{}:{}  {} -> {}\n",
            c.line,
            c.column,
            visible(&c.old),
            visible(&c.new)
        ));
    }
    out
}

fn print_diagnostics(file: &str, found: &[Value]) {
    for d in found {
        let text = |key: &str| d[key].as_str().unwrap_or_default();
        eprintln!(
            "{}:{}:{}  {}  {}",
            if d["file"].is_null() {
                file
            } else {
                text("file")
            },
            d["line"],
            d["column"],
            text("code"),
            text("message")
        );
        if !d["usage"].is_null() {
            eprintln!("  usage  {}", text("usage"));
        }
        if !d["similar"].is_null() {
            eprintln!("  did you mean '{}'?", text("similar"));
        }
    }
}

fn report(opt: &Options, ok: bool, applied: usize, rounds: usize, found: &[Value]) {
    println!(
        "{}",
        json!({"ok":ok,"file":opt.file,"applied":applied,"rounds":rounds,
            "remaining":found.len(),"diagnostics":found,"version":env!("CARGO_PKG_VERSION")})
    );
}

/// `larp check FILE --fix [--dry-run] [--json]`.
pub fn check(opt: &Options, src: &str) -> crate::syntax::Result<i32> {
    let mut current = src.to_owned();
    let mut changes = Vec::new();
    let mut rounds = 0usize;
    let mut remaining: Vec<Value>;
    let mut checked = None;
    loop {
        let (found, p) = status(&current, opt);
        remaining = found;
        if remaining.is_empty() {
            checked = p;
            break;
        }
        if rounds == ROUNDS {
            break;
        }
        let mut edits: Vec<Edit> = remaining.iter().filter_map(|d| edit(&current, d)).collect();
        edits.sort_by(|a, b| b.start.cmp(&a.start).then_with(|| b.end.cmp(&a.end)));
        let mut chosen: Vec<Edit> = Vec::new();
        for e in edits {
            if chosen
                .iter()
                .any(|o| e.start < o.end && o.start < e.end || e.start == o.start)
            {
                continue;
            }
            chosen.push(e);
        }
        if chosen.is_empty() {
            break;
        }
        for e in &chosen {
            let (line, column) = syntax::position(&current, e.start);
            changes.push(Change {
                line,
                column,
                old: current[e.start..e.end].to_owned(),
                new: e.text.clone(),
            });
        }
        for e in &chosen {
            current.replace_range(e.start..e.end, &e.text);
        }
        rounds += 1;
    }
    let ok = remaining.is_empty();
    let text = changes_text(&opt.file, &changes);
    if opt.dry_run {
        if opt.json {
            report(opt, ok, changes.len(), rounds, &remaining);
            eprint!("{text}");
        } else if opt.file == "-" {
            eprint!("{text}");
        } else {
            print!("{text}");
        }
        if !ok && !opt.json {
            print_diagnostics(&opt.file, &remaining);
        }
        return Ok(i32::from(!ok));
    }
    if ok {
        if !changes.is_empty() && opt.file != "-" {
            fs::write(&opt.file, &current).map_err(driver::io_error)?;
        }
        if opt.json {
            report(opt, true, changes.len(), rounds, &remaining);
        } else if opt.file == "-" {
            print!("{current}");
        } else if changes.is_empty() {
            let p = checked.expect("a passing check returns its program");
            let summary = format!(
                "{} buffer bytes, {} stored, call depth {}, {} tests",
                p.report["buffer_bytes"],
                p.report["storage_bytes"],
                p.report["max_call_depth"],
                p.tests.len()
            );
            println!("ok  {summary}");
        } else {
            println!("fixed {} diagnostics", changes.len());
        }
        return Ok(0);
    }
    if !changes.is_empty() && opt.file != "-" {
        fs::write(&opt.file, &current).map_err(driver::io_error)?;
    }
    if opt.json {
        report(opt, false, changes.len(), rounds, &remaining);
    } else {
        if !changes.is_empty() {
            if opt.file == "-" {
                eprint!("{text}");
            } else {
                print!("{text}");
            }
        }
        print_diagnostics(&opt.file, &remaining);
    }
    Ok(1)
}
