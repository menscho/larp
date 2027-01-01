use crate::ir;
use crate::json::{Value, json};
use crate::lower::{Body, emit_batch, lower};
use crate::memory::{HashMap, HashSet};
use crate::storage::Layout;
use crate::syntax::{Node, Result, Span};
use crate::types::*;
use std::fmt::Write as _;

#[derive(Default)]
pub struct Program {
    pub c: String,
    pub report: Value,
    pub tests: Vec<String>,
    pub crypto: bool,
    pub ui: bool,
    pub features: u32,
    pub gui: bool,
    pub buffered: bool,
    pub has_main: bool,
    pub constant: Option<(Vec<u8>, i32)>,
    pub module: Option<std::result::Result<ir::Module, ir::build::Unsupported>>,
    /// Entry functions, in source order for tests.
    pub roots: Vec<usize>,
    pub facts: Vec<Fact>,
}

/// What an edit reply needs to know about each function.
pub struct Fact {
    pub name: String,
    pub test: bool,
    pub effects: u16,
    pub buffers: u64,
}

#[derive(Default, Copy, Clone)]
struct State {
    visiting: bool,
    scratch: bool,
    depth: usize,
    effects: u16,
}

fn visit(
    i: usize,
    fs: &[Function],
    code: &[Body],
    state: &mut [State],
    level: usize,
) -> Result<State> {
    let f = &fs[i];
    if state[i].visiting {
        return Err(f.span.err(
            "E_RECURSION",
            format!("call cycle through '{}', use a loop", f.name),
        ));
    }
    if level > 128 {
        return Err(f.span.err("E_LIMIT", "maximum call depth 128"));
    }
    if state[i].depth != 0 {
        return Ok(state[i]);
    }
    state[i].visiting = true;
    let mut effects_used = code[i].effects;
    let mut scratch = code[i].buffers != 0;
    let mut depth = 1;
    let mut effect_site = f.span;
    for call in &code[i].calls {
        let span = call.span;
        let child = visit(call.target, fs, code, state, level + 1)?;
        scratch |= child.scratch;
        if call.worker && (child.effects != 0 || child.scratch) {
            return Err(span.err(
                "E_EFFECT",
                "workers require pure functions without static buffers",
            ));
        }
        if call.in_window && child.effects & UI != 0 {
            return Err(span.err("E_UI", "cannot open another window inside a window action"));
        }
        if call.stdin_borrowed && child.effects & INPUT != 0 {
            return Err(span.err(
                "E_EFFECT",
                "cannot call an input function inside a stdin loop",
            ));
        }
        depth = depth.max(1 + child.depth);
        if depth > 128 {
            return Err(span.err("E_LIMIT", "maximum call depth 128"));
        }
        effects_used |= child.effects;
        if f.allow.is_some_and(|mask| child.effects & !mask != 0) {
            effect_site = span;
        }
    }
    if let Some(mask) = f.allow
        && effects_used & !mask != 0
    {
        let extra = effects(effects_used & !mask).join(" ");
        return Err(effect_site.err(
            "E_EFFECT",
            format!("'{}' uses undeclared effects: {extra}", f.name),
        ));
    }
    state[i] = State {
        visiting: false,
        scratch,
        depth,
        effects: effects_used,
    };
    Ok(state[i])
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    Check,
    Validate,
    /// Validate and return a Fact for each function.
    Facts,
    Build,
    Test,
    /// Prepare for the evaluator only, with tests as roots when set.
    Run(bool),
    /// Prepare every pure function of scalar parameters for direct calls.
    Probe,
}

#[derive(Default)]
pub struct Session {
    bodies: Vec<Body>,
    starts: Vec<u32>,
}
pub fn compile(
    nodes: &[Node],
    goal: Goal,
    budget: Option<u64>,
    storage_limit: Option<u64>,
) -> Result<Program> {
    compile_inner(nodes, goal, budget, storage_limit, None)
}
// Patch is only supplied for a single body edit with an identical signature
// in the same slot. Every call edge and resource policy is rechecked.
pub fn compile_inner(
    nodes: &[Node],
    goal: Goal,
    budget: Option<u64>,
    storage_limit: Option<u64>,
    mut session: Option<(&mut Session, Option<usize>)>,
) -> Result<Program> {
    if nodes.iter().any(|n| matches!(n.call(), Ok(("import", _)))) {
        return Err(crate::failure(
            "E_IMPORT",
            "use a source file to resolve local imports",
        ));
    }
    let (records, nodes) = crate::records::Records::parse(nodes)?;
    let testing = matches!(goal, Goal::Test | Goal::Run(true));
    let checking = !matches!(goal, Goal::Build | Goal::Test);
    let probing = goal == Goal::Probe;
    let brief = matches!(goal, Goal::Validate | Goal::Facts | Goal::Run(_)) || probing;
    let mut functions = Vec::new();
    let mut symbols = HashMap::default();
    let mut tests = Vec::new();
    let mut test_names = HashSet::default();
    for (i, node) in nodes.iter().enumerate() {
        if !matches!(node.call(), Ok(("fn" | "test", _))) {
            if symbols.contains_key("main") {
                return Err(node.span.err(
                    "E_MAIN",
                    "top-level statements cannot follow an explicit main",
                ));
            }
            symbols.insert("main", i);
            functions.push(Function {
                name: "main",
                span: node.span,
                params: vec![],
                ret: I32,
                allow: None,
                body: &nodes[i..],
                test: false,
                script: true,
            });
            break;
        }
        let f = Function::parse(node, &records)?;
        if f.test {
            if !test_names.insert(f.name) {
                return Err(f.span.err("E_DUP", "duplicate test name"));
            }
            if !matches!(goal, Goal::Validate) {
                tests.push(f.name.to_owned());
            }
        } else if symbols.insert(f.name, i).is_some() {
            return Err(f
                .span
                .err("E_DUP", format!("duplicate function '{}'", f.name)));
        }
        functions.push(f);
    }
    if nodes.is_empty() {
        return Err(Span::default().err("E_TOP", "expected a statement, fn or test"));
    }
    let plan_storage = !brief || storage_limit.is_some();
    let mut reused = 0;
    let lowered = (0..functions.len()).map(|i| {
        if let Some((cache, Some(changed))) = session.as_ref()
            && *changed != i
            && let Some(old) = cache.bodies.get(i)
            && (checking
                || cache.starts[i] == functions[i].span.start
                || !old.code.contains("L_TRAP("))
            && !old.calls.iter().any(|c| c.target == *changed)
        {
            let mut b = old.clone();
            for c in &mut b.calls {
                c.span.start = c.span.start - cache.starts[i] + functions[i].span.start;
                c.span.end = c.span.end - cache.starts[i] + functions[i].span.start;
            }
            reused += 1;
            return Ok(b);
        }
        lower(i, &records, &functions, &symbols, !checking, plan_storage)
    });
    // Signatures are settled, so errors in different bodies are independent.
    let mut bodies = Vec::with_capacity(functions.len());
    let mut failed: Option<crate::syntax::Error> = None;
    for body in lowered {
        match (body, &mut failed) {
            (Ok(b), _) => bodies.push(b),
            (Err(e), None) => failed = Some(e),
            (Err(e), Some(first)) => {
                first.more.push(e);
                if first.more.len() == 9 {
                    break;
                }
            }
        }
    }
    if let Some(e) = failed {
        return Err(e);
    }
    let mut state = vec![State::default(); functions.len()];
    let mut report = Vec::new();
    let mut roots = Vec::new();
    let mut facts = Vec::new();
    let detailed = goal == Goal::Facts || probing || session.is_some();
    for (i, f) in functions.iter().enumerate() {
        let s = visit(i, &functions, &bodies, &mut state, 1)?;
        let plain = |p: &Param| p.mode == Mode::Value && !matches!(p.ty, Ty::Named(_) | Ty::Unit);
        let root = match goal {
            Goal::Probe => s.effects == 0 && f.name != "main" && f.params.iter().all(plain),
            _ => testing || f.name == "main",
        };
        if root && f.test == testing {
            roots.push(i);
        }
        if detailed {
            facts.push(Fact {
                name: f.name.to_owned(),
                test: f.test,
                effects: s.effects,
                buffers: bodies[i].buffers,
            });
        }
        if brief {
            continue;
        }
        let params = f
            .params
            .iter()
            .map(|p| {
                let ty = match p.mode {
                    Mode::Read => format!("(ro {})", p.ty),
                    Mode::Write => format!("(rw {})", p.ty),
                    Mode::Value => records.name(p.ty),
                };
                json!({"name":p.name,"type":ty})
            })
            .collect::<Vec<_>>();
        let mut info = json!({"name":f.name,"test":f.test,"result":records.name(f.ret),
            "effects":effects(s.effects),"depth":s.depth,"own_buffer_bytes":bodies[i].buffers});
        info["params"] = Value::Array(params);
        report.push(info);
    }
    let max = budget.unwrap_or(0x7fff_ffff).min(0x7fff_ffff);
    // If even unreachable declarations fit, a validation with no storage
    // budget needs neither the reachability walk nor a pool layout.
    let quick = matches!(goal, Goal::Validate | Goal::Facts) && !plan_storage;
    if quick && bodies.iter().map(|b| b.buffers).sum::<u64>() <= max {
        return Ok(Program {
            facts,
            ..Program::default()
        });
    }
    let has_main = symbols.contains_key("main");
    // A library with no entry point reports the cost of all definitions.
    if !testing && !has_main && !probing {
        roots.extend((0..functions.len()).filter(|&i| !functions[i].test));
    }
    let mut live = vec![false; functions.len()];
    let mut pending = roots.clone();
    let mut bytes = 0;
    let mut float_print = false;
    let mut crypto = false;
    let mut features = 0;
    let mut aes = false;
    let mut hex = false;
    let mut effects_used = 0;
    let mut byte_counts = 0;
    let mut byte_finds = 0;
    let mut byte_sums = 0;
    let mut pools: Vec<Layout> = Vec::new();
    let mut batch_ops = 0;
    let mut decimal_input = false;
    let (mut cuts, mut dicts, mut items, mut sorts, mut int_parse, mut float_parse) =
        (false, false, false, false, false, false);
    let mut packed_bits = 0;
    let mut copies = 0;
    let (mut fused, mut narrowed, mut checks, mut zero) = (0, 0, 0, 0);
    let mut repeat = false;
    while let Some(i) = pending.pop() {
        if live[i] {
            continue;
        }
        live[i] = true;
        bytes += bodies[i].buffers;
        if bodies[i].buffers != 0 {
            let depth = state[i].depth;
            if pools.len() <= depth {
                pools.resize(depth + 1, Layout::default());
            }
            pools[depth].include(&bodies[i].peak);
        }
        float_print |= bodies[i].float_print;
        crypto |= bodies[i].crypto;
        features |= bodies[i].features;
        aes |= bodies[i].aes;
        hex |= bodies[i].hex;
        effects_used |= bodies[i].effects;
        byte_counts += bodies[i].byte_counts;
        byte_finds += bodies[i].byte_finds;
        byte_sums += bodies[i].byte_sums;
        batch_ops += bodies[i].batches.len();
        decimal_input |= bodies[i].decimal_input;
        items |= bodies[i].items;
        sorts |= bodies[i].sorts;
        dicts |= bodies[i].dicts;
        cuts |= bodies[i].cuts;
        int_parse |= bodies[i].int_parse;
        float_parse |= bodies[i].float_parse;
        packed_bits += bodies[i].packed_bits;
        fused += bodies[i].fused;
        narrowed += bodies[i].narrowed;
        zero += bodies[i].zero_elided;
        copies += bodies[i].copies_removed;
        checks += bodies[i].checks_removed;
        repeat |= bodies[i].repeat_output
            || bodies[i]
                .calls
                .iter()
                .any(|c| c.repeated && state[c.target].effects & OUTPUT != 0);
        pending.extend(bodies[i].calls.iter().map(|call| call.target));
    }
    if bytes > max {
        return Err(Span::default().err(
            "E_BUDGET",
            format!("declared buffers require {bytes} bytes, limit {max}"),
        ));
    }
    let storage: u64 = pools.iter().map(Layout::bytes).sum();
    if let Some(limit) = storage_limit
        && storage > limit
    {
        return Err(Span::default().err(
            "E_STORAGE",
            format!("buffer storage requires {storage} bytes after reuse, limit {limit}"),
        ));
    }
    let mut c = String::new();
    let ui = effects_used & UI != 0;
    let out_bytes = if !ui
        && features & THREADS == 0
        && repeat
        && storage + 8192 <= storage_limit.unwrap_or(u64::MAX)
    {
        8192
    } else {
        0
    };
    let gui = ui && effects_used & (INPUT | OUTPUT) == 0;
    let wanted = !matches!(goal, Goal::Check | Goal::Validate | Goal::Facts);
    let module = (wanted && !roots.is_empty()).then(|| {
        let depth = |i: usize| state[i].depth;
        let target = ir::build::Target {
            goal,
            compact: storage_limit.is_some() && (crypto || ui || features & (WINDOWS | JSON) != 0),
        };
        ir::build::build(&functions, &symbols, &records, &live, depth, &roots, target)
    });
    if brief {
        return Ok(Program {
            tests,
            has_main,
            module,
            roots,
            facts,
            ..Program::default()
        });
    }
    let mut summary = json!({"buffer_bytes":bytes,"tests":tests,
        "copies_removed":copies,"loops_fused":fused,"narrowed_bytes":narrowed,"checks_eliminated":checks,"zero_fill_elided_bytes":zero,
        "output_buffer_bytes":out_bytes,"static_bytes":storage+out_bytes,
        "storage_bytes":storage,"reused_bytes":bytes-storage,"byte_sum_ops":byte_sums,
        "byte_find_ops":byte_finds,
        "packed_bool_elements":packed_bits,"byte_count_ops":byte_counts,"batch_ops":batch_ops,
        "max_call_depth":roots.iter().map(|&i|state[i].depth).max().unwrap_or(0)});
    summary["functions"] = Value::Array(report);
    if ui || crypto {
        summary["uses_crypto"] = json!(crypto);
        summary["uses_ui"] = json!(ui);
        summary["subsystem"] = json!(if gui { "windows" } else { "console" });
    }
    if session.is_some() {
        summary["reused_functions"] = json!(reused);
        summary["checked_functions"] = json!(functions.len() - reused);
    }
    let publish = |cache: &mut Session, bodies: Vec<Body>| {
        cache.bodies = bodies;
        cache.starts = functions.iter().map(|f| f.span.start).collect();
    };
    if goal == Goal::Check {
        if let Some((cache, _)) = session.take() {
            publish(cache, bodies);
        }
        return Ok(Program {
            report: summary,
            tests,
            has_main,
            facts,
            ..Program::default()
        });
    }
    // Finish short programs without input here. Traps keep the usual path.
    let constant = match &module {
        Some(Ok(m)) if effects_used & !OUTPUT == 0 => {
            let limits = ir::eval::Limits {
                fuel: 200_000,
                output: 65536,
                storage: 1 << 20,
            };
            let o = ir::eval::run(m, m.entry, &[], &[], &limits);
            match o.end {
                ir::eval::End::Exit(status) if o.err.is_empty() => Some((o.out, status)),
                _ => None,
            }
        }
        _ => None,
    };
    if !records.items.is_empty() {
        c.push_str("#define L_RECORDS\n");
    }
    if features & WINDOWS != 0 {
        c.push_str("#define L_WINSDK\n");
    }
    for (flag, name) in [
        (JSON, "JSON"),
        (FILES, "FILES"),
        (HTTP, "NET"),
        (SQL, "SQL"),
        (PACK, "PACK"),
        (KEYS, "VAULT"),
        (THREADS, "THREADS"),
        (DESKTOP, "DESKTOP"),
        (GPU, "GPU"),
    ] {
        if features & flag != 0 {
            writeln!(c, "#define L_{name}").unwrap();
        }
    }
    if out_bytes != 0 {
        c.push_str("#define L_BUFFER\n");
    }
    if float_print {
        c.push_str("#define L_FLOAT_PRINT\n");
    }
    c.push_str(include_str!("runtime.c"));
    c.push('\n');
    if features & TEXT != 0 {
        c.push_str(include_str!("text.c"));
        c.push('\n');
    }
    if features & WINDOWS != 0 {
        c.push_str(include_str!("services.c"));
        c.push('\n');
    }
    if hex || ui {
        c.push_str(include_str!("hex.c"));
        c.push('\n');
    }
    if crypto {
        c.push_str(include_str!("crypto.c"));
        if aes {
            c.push_str(include_str!("aes.c"));
        }
        c.push('\n');
    }
    if ui {
        c.push_str(include_str!("ui.c"));
        if features & DESKTOP != 0 {
            c.push_str(include_str!("desktop.c"));
        }
        if features & GPU != 0 {
            c.push_str(include_str!("canvas.c"));
        }
        c.push('\n');
    }
    let args = effects_used & ARGS != 0;
    for (used, text) in [
        (decimal_input, include_str!("decimal.c")),
        (
            items || byte_counts + byte_sums + byte_finds != 0,
            include_str!("count.c"),
        ),
        (items, include_str!("items.c")),
        (sorts, include_str!("sort.c")),
        (dicts, include_str!("dict.c")),
        (cuts, include_str!("cut.c")),
        (int_parse, include_str!("parse.c")),
        (float_print || float_parse, include_str!("float.c")),
        (args, include_str!("args.c")),
    ] {
        if used {
            c.push_str(text);
            c.push('\n');
        }
    }
    records.emit(&mut c);
    for (depth, pool) in pools.iter().enumerate() {
        pool.declare(&mut c, depth);
    }
    if batch_ops != 0 {
        let mut emitted = HashSet::default();
        for (i, body) in bodies.iter().enumerate() {
            if live[i] {
                for &j in &body.batches {
                    if emitted.insert(j) {
                        c.push_str(&emit_batch(j, &functions, &symbols)?);
                    }
                }
            }
        }
    }
    for (i, f) in functions.iter().enumerate() {
        if live[i] {
            writeln!(c, "{};", f.prototype(i)).unwrap();
        }
    }
    for (i, b) in bodies.iter().enumerate() {
        if live[i] {
            b.peak.aliases(&mut c, i, state[i].depth);
            c.push_str(&b.code);
        }
    }
    c.push_str("static int32_t l_entry(void) {\n");
    if ui {
        c.push_str("SetProcessDpiAwarenessContext((void *)(intptr_t)-4);\n");
    }
    if testing {
        for &i in &roots {
            let name = functions[i].name;
            writeln!(
                c,
                "l_write(1, \"{name}\\n\", {});\nif (!f{i}()) return 1;",
                name.len() + 1
            )
            .unwrap();
        }
        c.push_str("return 0;\n");
    } else if let Some(i) = symbols.get("main") {
        writeln!(c, "return f{i}();").unwrap();
    } else {
        c.push_str("return 0;\n");
    }
    let (windows, posix) = if args {
        (
            "l_args_init(); ",
            "int argc, char **argv) { l_argc=argc; l_argv=argv; ",
        )
    } else {
        ("", "void) { ")
    };
    write!(
        c,
        "}}\n#ifdef _WIN32\nvoid mainCRTStartup(void) {{ {windows}int status=l_entry(); l_flush(); ExitProcess((unsigned)status); }}\n#else\nint main({posix}int status=l_entry(); l_flush(); return status; }}\n#endif\n"
    )
    .unwrap();
    if let Some((cache, _)) = session {
        publish(cache, bodies);
    }
    Ok(Program {
        c,
        report: summary,
        tests,
        crypto,
        ui,
        gui,
        buffered: out_bytes != 0,
        features,
        has_main,
        constant,
        module,
        roots,
        facts,
    })
}
