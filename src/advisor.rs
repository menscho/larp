use crate::{
    failure,
    json::{self, Value, json},
    syntax::{self, Form, Node, Result},
};

/// The machine-readable language contract, stored once.
pub static SPEC: &str = include_str!("../docs/spec.json");

pub fn spec() -> Value {
    json::parse(SPEC).ok().expect("a valid contract")
}

pub fn doc(name: &str) -> Result<Value> {
    let spec: Value = spec();
    for section in ["forms", "effects", "report"] {
        if let Some(v) = spec[section].get(name) {
            return Ok(json!({"name":name,"section":section,"usage":v}));
        }
    }
    for (group, ops) in spec["operators"].as_object().unwrap().iter() {
        if ops.as_array().is_some_and(|a| a.iter().any(|s| s == name)) || ops.get(name).is_some() {
            return Ok(json!({"name":name,"section":group,"usage":ops.get(name).unwrap_or(ops)}));
        }
    }
    spec.get(name)
        .cloned()
        .ok_or_else(|| failure("E_NAME", format!("unknown topic '{name}'")))
}

fn shorter(n: &Node, out: &mut Vec<Value>) {
    if out.len() >= 64 {
        return;
    }
    if let Ok(("set", [id, add])) = n.call()
        && let Ok(("+", [a, b])) = add.call()
        && id.name().is_ok_and(|s| a.is(s))
    {
        let mut v = String::new();
        b.compact(&mut v);
        let text = format!("(+= {} {v})", id.atom().unwrap());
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
pub fn optimize(nodes: &[Node], mut report: Value) -> Value {
    let mut suggestions = Vec::new();
    for n in nodes {
        shorter(n, &mut suggestions);
    }
    let mut advice = Vec::new();
    if report["reused_bytes"] != 0 {
        advice.push("Use --max-storage to lock in the measured buffer footprint.");
    }
    if report["output_buffer_bytes"] != 0 {
        advice.push("Use (flush) at protocol boundaries on pipes.");
    }
    if report["byte_sum_ops"] != 0 || report["byte_find_ops"] != 0 || report["byte_count_ops"] != 0
    {
        advice.push("Benchmark --native when distributing only to the same CPU.");
    }
    if report["buffer_bytes"] != 0 && report["reused_bytes"] == 0 {
        advice.push("Check whether earlier last uses can shorten overlapping buffer lifetimes.");
    }
    report["memory_saved"] = report["reused_bytes"].clone();
    report["suggestions"] = json!(suggestions);
    report["advice"] = json!(advice);
    report["compact_source"] = json!(syntax::compact(nodes));
    report
}
