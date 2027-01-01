//! Interleave independent scalar loops on a single core. Only the sum of
//! completed groups is observable. A failed guard replays the group serially.
use super::{Local, Lower, Value};
use crate::memory::HashMap;
use crate::syntax::{Form, Node, Result};
use crate::types::{Function, Mode, Ty, U64};
use std::fmt::Write as _;

// Five lanes overlapped long dependency chains well on the reference x64 CPU
// without increasing the code size of the variable-shift loop.
const LANES: usize = 5;
const LOCAL_OPS: &[&str] = &[
    "let", "var", "set", "+=", "assert", "if", "not", "and", "or", "ctz", "clz", "popcnt",
    "bitnot", "neg", "min", "max", "+", "-", "*", "/", "%", "&", "|", "^", "<<", ">>", "==", "!=",
    "<", "<=", ">", ">=",
];

// Keep this a positive list. No calls, buffers, I/O, nested loops, nonlocal
// control flow or do blocks. A well-typed condition therefore has no writes
// and can be retested after its lane has finished.
fn local(n: &Node, remaining: &mut usize) -> bool {
    if *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    if matches!(n.form, Form::Atom(_)) {
        return true;
    }
    let Ok((op, args)) = n.call() else {
        return false;
    };
    (LOCAL_OPS.contains(&op) || Ty::parse(op).is_some())
        && args.iter().all(|arg| local(arg, remaining))
}

fn eligible(f: &Function) -> bool {
    let [p] = f.params.as_slice() else {
        return false;
    };
    let [init @ .., repeat, result] = &*f.body else {
        return false;
    };
    let Ok(("while", args)) = repeat.call() else {
        return false;
    };
    // Bound the analysis per call site and the amount of code to unroll.
    let mut remaining = 128;
    p.ty == U64
        && p.mode == Mode::Value
        && f.ret == U64
        && (1..=8).contains(&init.len())
        && result.name().is_ok()
        && init.iter().chain(args).all(|n| local(n, &mut remaining))
}

impl Lower<'_> {
    // Match only acc += f(i). The ordinary loop still goes through the full
    // type checker, call graph and effect analysis, including empty ranges.
    pub(super) fn reduction(&self, id: &Node, body: &[Node]) -> Option<(usize, String)> {
        let [update] = body else { return None };
        let (name, call) = super::addition(update)?;
        let Local::Scalar(acc, true) = self.lookup(name)? else {
            return None;
        };
        let target = self.batch_target(id, call)?;
        (acc.ty == U64).then(|| (target, acc.code.clone()))
    }

    pub(super) fn batch_target(&self, id: &Node, call: &Node) -> Option<usize> {
        let (op, [arg]) = call.call().ok()? else {
            return None;
        };
        if !arg.is(id.name().ok()?) {
            return None;
        }
        let &target = self.symbols.get(op)?;
        (self.plain() && eligible(&self.functions[target])).then_some(target)
    }

    pub(super) fn batch_prefix(
        &mut self,
        target: usize,
        acc: &str,
        lo: Value,
        hi: &Value,
    ) -> Value {
        let cursor = self.eval(U64, lo.code);
        let (i, end) = (&cursor.code, &hi.code);
        self.line(format_args!(
            "#ifndef LARP_SMALL\n\
             while ({i} < {end} && {end} - {i} >= {LANES} && batch{target}({i}, &{acc}))\n\
             {i} += {LANES};\n\
             #endif"
        ));
        cursor
    }
}

/// Emit once per used callee, after the scalar version has been validated.
pub fn emit_batch(
    index: usize,
    functions: &[Function],
    symbols: &HashMap<&str, usize>,
) -> Result<String> {
    let f = &functions[index];
    let [init @ .., repeat, result] = &*f.body else {
        unreachable!()
    };
    let ("while", [cond, body @ ..]) = repeat.call()? else {
        unreachable!()
    };
    let records = crate::records::Records::default();
    let mut c = Lower::new(&records, functions, symbols, true);
    c.speculative = true;
    c.scopes[0].insert(
        f.params[0].name,
        Local::Scalar(Value::new(U64, "(first + lane)"), false),
    );
    let lanes = format!(
        "#ifdef __clang__\n#pragma clang loop unroll(full)\n#endif\n\
         for (unsigned lane = 0; lane < {LANES}; ++lane) {{"
    );
    c.sequence(init, None)?;
    let mut code = format!(
        "#ifndef LARP_SMALL\nstatic inline _Bool batch{index}(uint64_t first, uint64_t *total) {{\n"
    );
    // Only top-level bindings survive between steps. Keep temporary values
    // inside their original scope, and forget per-iteration shift facts.
    for (j, node) in init.iter().enumerate() {
        if let Ok(("let" | "var", [id, _])) = node.call() {
            let Some(Local::Scalar(v, _)) = c.scopes[0].get_mut(id.name()?) else {
                unreachable!()
            };
            writeln!(code, "{} s{j}[{LANES}];", v.ty.c()).unwrap();
            writeln!(c.body.code, "s{j}[lane] = {};", v.code).unwrap();
            *v = Value::new(v.ty, format!("s{j}[lane]"));
        }
    }
    writeln!(code, "{lanes}\n{}}}", c.body.code).unwrap();
    c.body.code.clear();
    c.line("for (;;) {\n_Bool active = 0;");
    c.line(&lanes);
    let test = c.typed(cond, Ty::Bool)?;
    c.line(format_args!("if ({}) {{\nactive = 1;", test.code));
    c.scopes.push(HashMap::default());
    c.sequence(body, Some(Ty::Unit))?;
    c.scopes.pop();
    c.line("}\n}\nif (!active) break;\n}");
    c.line(&lanes);
    let value = c.typed(result, U64)?;
    c.line(format_args!(
        "*total += {};\n}}\nreturn 1;\n}}\n#endif",
        value.code
    ));
    code.push_str(&c.body.code);
    Ok(code)
}
