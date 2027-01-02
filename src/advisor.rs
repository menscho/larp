use crate::{
    failure,
    json::{self, Value, json},
    syntax::{self, Form, Node, Result},
};

/// The machine-readable language contract, stored once.
pub fn contract() -> &'static str {
    embedded_text!("docs/spec.json")
}

pub fn spec() -> Value {
    json::parse(contract()).ok().expect("a valid contract")
}

pub fn operator<'a>(spec: &'a Value, name: &str) -> Option<(&'a str, String)> {
    spec["operators"]
        .as_object()?
        .iter()
        .find_map(|(group, ops)| {
            let text = if ops["names"].as_array()?.iter().any(|s| s == name) {
                ops["usage"].as_str()?.replace("(OP ", &format!("({name} "))
            } else {
                ops.get(name)?
                    .as_str()
                    .filter(|_| name != "usage")?
                    .to_owned()
            };
            Some((group, text))
        })
}

pub fn doc(name: &str) -> Result<Value> {
    let spec: Value = spec();
    for section in ["forms", "effects", "report", "modules"] {
        if let Some(v) = spec[section].get(name) {
            return Ok(json!({"name":name,"section":section,"usage":v}));
        }
    }
    if let Some((group, usage)) = operator(&spec, name) {
        return Ok(json!({"name":name,"section":group,"usage":usage}));
    }
    if let Some(module) = crate::modules::offers(name)
        && !name.starts_with('_')
        && let Some(entries) = spec["modules"][module].as_array()
        && let Some(entry) = entries
            .iter()
            .find(|e| e.as_str().and_then(|s| s.split(['(', ' ', ')']).nth(1)) == Some(name))
    {
        return Ok(json!({"name":name,"section":module,"usage":entry}));
    }
    spec.get(name)
        .cloned()
        .ok_or_else(|| failure("E_NAME", format!("unknown topic '{name}'")))
}

fn shorter(n: &Node, out: &mut Vec<Value>) {
    if out.len() >= 64 {
        return;
    }
    if let Ok(("set", [id, expr])) = n.call()
        && let Ok((op, [a, b])) = expr.call()
        && let Some(assign) = match op {
            "+" => Some("+="),
            "-" => Some("-="),
            "*" => Some("*="),
            "|" => Some("|="),
            "&" => Some("&="),
            "^" => Some("^="),
            _ => None,
        }
        && id.name().is_ok_and(|s| a.is(s))
    {
        let mut v = String::new();
        b.compact(&mut v);
        let text = format!("({assign} {} {v})", id.atom().unwrap());
        out.push(
            json!({"start":n.span.start,"end":n.span.end,"replacement":text,"tokens_saved":4}),
        );
        return;
    }
    if let Form::List(items) = &n.form {
        for arg in items.iter() {
            shorter(arg, out);
        }
    }
}

fn scan_advice(n: &Node, flags: &mut [bool; 3]) {
    if let Ok((head, args)) = n.call() {
        match (head, args) {
            ("dict", [_, args @ ..]) if !crate::types::dict_args(args).1.is_empty() => {
                flags[0] = true
            }
            ("read", _) => flags[1] = true,
            ("for", [_, src, ..]) if matches!(src.call(), Ok(("chunks", _))) => flags[2] = true,
            _ => {}
        }
    }
    if let Form::List(items) = &n.form {
        for arg in items.iter() {
            scan_advice(arg, flags);
        }
    }
}

pub fn optimize(nodes: &[Node], mut report: Value) -> Value {
    let mut suggestions = Vec::new();
    let mut flags = [false; 3];
    for n in nodes {
        shorter(n, &mut suggestions);
        scan_advice(n, &mut flags);
    }
    let bytes = |key: &str| report[key].as_u64().unwrap_or(0);
    let saved = bytes("buffer_bytes").saturating_sub(bytes("storage_bytes"));
    let mut advice = Vec::new();
    if saved != 0 {
        advice.push("Use --max-storage to lock in the measured buffer footprint.");
    } else if bytes("buffer_bytes") != 0 {
        advice.push("Check whether earlier last uses can shorten overlapping buffer lifetimes.");
    }
    if bytes("output_buffer_bytes") != 0 {
        advice.push("Use (flush) at protocol boundaries on pipes.");
    }
    if flags[0] {
        advice.push("Omit the size from (dict d) or (dict d T) when the key count is unknown.");
    }
    let fast_paths = crate::program::compile(nodes, crate::program::Goal::Run(false), None, None)
        .ok()
        .and_then(|p| p.module)
        .and_then(|m| m.ok())
        .map(|mut m| {
            crate::ir::opt::optimize(&mut m);
            crate::ir::native::fast_paths(&m)
        })
        .unwrap_or_default();
    if flags[1] || flags[2] {
        advice.push("Prefer (sum), (count_eq), (lines), (words) or (ints) where they fit: they use vectorized kernels.");
    }
    report["memory_saved"] = json!(saved);
    report["fast_paths"] = json!(fast_paths);
    report["suggestions"] = json!(suggestions);
    report["advice"] = json!(advice);
    report["compact_source"] = json!(syntax::compact(nodes));
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_vectorized_fast_paths() {
        for (src, want) in [
            (include_str!("../bench/held/hex.larp"), "host_hex_encode"),
            (include_str!("../bench/held/blur.larp"), "host_box3_u8"),
            ("(print (sum (ints)))", "host_sum_digits"),
        ] {
            let nodes = syntax::parse(src).unwrap();
            let report = optimize(&nodes, json!({}));
            let paths = report["fast_paths"].as_array().unwrap();
            assert!(
                paths.iter().any(|v| v.as_str() == Some(want)),
                "missing {want} in {paths:?}"
            );
        }
    }
}
