use crate::ir;
use crate::json::{Value, json};
use crate::lower::{Body, Instances, emit_batch, lower};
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
    /// What keeps this program from the C route, if anything.
    pub modern: Option<&'static str>,
    pub module: Option<std::result::Result<ir::Module, ir::build::Unsupported>>,
    /// Entry functions, in source order for tests.
    pub roots: Vec<usize>,
    pub facts: Vec<Fact>,
}

/// A program in the plain form. It has one entry and no tests.
pub fn plain(src: &str) -> Result<Program> {
    let module = ir::build::plain::compile(&crate::plain::parse(src)?)?;
    let report = json!({"buffer_bytes":0,"tests":[],"max_call_depth":0,
        "storage_bytes":u64::from(module.storage),"functions":[]});
    Ok(Program {
        // Nothing compiles this text, but it identifies the program.
        c: src.into(),
        report,
        has_main: true,
        modern: Some("the plain form"),
        module: Some(Ok(module)),
        ..Program::default()
    })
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
    /// Position in the walk, from one, and the first one that it can reach.
    order: u32,
    low: u32,
    done: bool,
    scratch: bool,
    /// Functions that can call each other form one level.
    depth: usize,
    /// The most calls that can be active below and including this one.
    nest: u64,
    effects: u16,
    /// Functions that can call each other share a number, others have zero.
    group: u32,
}

/// Visit callees first and settle each group of mutual callers at once.
struct Walk<'a> {
    fs: &'a [Function<'a>],
    code: &'a [Body],
    state: Vec<State>,
    open: Vec<usize>,
    order: u32,
    groups: u32,
}

impl Walk<'_> {
    fn visit(&mut self, i: usize, level: usize) -> Result<()> {
        if level > 128 {
            return Err(self.fs[i].span.err("E_LIMIT", "maximum call depth 128"));
        }
        self.order += 1;
        (self.state[i].order, self.state[i].low) = (self.order, self.order);
        let mut low = self.order;
        self.open.push(i);
        let code = self.code;
        for call in &code[i].calls {
            let j = call.target;
            if self.state[j].order == 0 {
                self.visit(j, level + 1)?;
            }
            if !self.state[j].done {
                low = low.min(self.state[j].low);
            }
        }
        self.state[i].low = low;
        if low == self.state[i].order {
            let at = self.open.iter().rposition(|k| *k == i).unwrap();
            let mut members = self.open.split_off(at);
            members.sort_unstable();
            self.settle(&members)?;
        }
        Ok(())
    }

    fn settle(&mut self, members: &[usize]) -> Result<()> {
        let code = self.code;
        let calls = || members.iter().flat_map(|&i| &code[i].calls);
        let cyclic = calls().any(|c| members.contains(&c.target));
        let mut s = State {
            done: true,
            depth: 1,
            ..State::default()
        };
        for &i in members {
            s.effects |= code[i].effects;
            s.scratch |= code[i].buffers + code[i].tables != 0;
        }
        for c in calls().filter(|c| !members.contains(&c.target)) {
            let child = self.state[c.target];
            s.effects |= child.effects;
            s.scratch |= child.scratch;
            s.depth = s.depth.max(1 + child.depth);
            s.nest = s.nest.max(child.nest);
            if s.depth > 128 {
                return Err(c.span.err("E_LIMIT", "maximum call depth 128"));
            }
        }
        s.nest += 1;
        if cyclic {
            self.groups += 1;
            s.group = self.groups;
            s.nest += ir::NEST - 1;
        }
        for &i in members {
            self.state[i] = State {
                order: self.state[i].order,
                ..s
            };
        }
        members.iter().try_for_each(|&i| self.allowed(i))
    }

    fn allowed(&self, i: usize) -> Result<()> {
        let f = &self.fs[i];
        let mut effect_site = f.span;
        for call in &self.code[i].calls {
            let span = call.span;
            let child = self.state[call.target];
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
            if f.allow.is_some_and(|mask| child.effects & !mask != 0) {
                effect_site = span;
            }
        }
        if let Some(mask) = f.allow
            && self.state[i].effects & !mask != 0
        {
            let extra = effects(self.state[i].effects & !mask).join(" ");
            return Err(effect_site.err(
                "E_EFFECT",
                format!("'{}' uses undeclared effects: {extra}", f.name),
            ));
        }
        Ok(())
    }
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
    let expanded = crate::expand::expand(nodes)?;
    let nodes = expanded.as_deref().unwrap_or(nodes);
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
                body: Code::Source(&nodes[i..]),
                test: false,
                script: true,
                binds: vec![],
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
    // Signatures are settled, so errors in different bodies are independent.
    let mut bodies = Vec::with_capacity(functions.len());
    let mut failed: Option<crate::syntax::Error> = None;
    let written = functions.len();
    let generic = functions.iter().any(Function::generic);
    let mut instances = Instances::default();
    let mut one = |i: usize, functions: &[Function], instances: &Instances| {
        if functions[i].generic() {
            return Ok(Body::default());
        }
        if !generic
            && let Some((cache, Some(changed))) = session.as_ref()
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
        let emit = !checking;
        lower(
            i,
            &records,
            functions,
            &symbols,
            instances,
            emit,
            plan_storage,
        )
        .map_err(|mut e| {
            // Types only know their number. Ten comes before one.
            for k in (0..records.items.len()).rev() {
                if !e.message.contains("type#") {
                    break;
                }
                let name = &records.items[k].0;
                e.message = e.message.replace(&format!("type#{k}"), name);
            }
            for (c, ty) in &functions[i].binds {
                let text = format!(" ({} is {})", *c as char, records.name(*ty));
                e.message.push_str(&text);
            }
            e
        })
    };
    // Calls of generic functions append instances while this runs.
    for i in 0.. {
        if i == functions.len() {
            break;
        }
        match (one(i, &functions, &instances), &mut failed) {
            (Ok(mut b), _) => {
                for (g, binds) in std::mem::take(&mut b.wants) {
                    if functions.len() - written == 1024 {
                        let text = "maximum 1024 instances of generic functions";
                        return Err(functions[g].span.err("E_LIMIT", text));
                    }
                    let f = functions[g].instance(&binds, &records);
                    instances.insert((g, binds), functions.len());
                    functions.push(f);
                }
                bodies.push(b);
            }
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
    let mut walk = Walk {
        fs: &functions,
        code: &bodies,
        state: vec![State::default(); functions.len()],
        open: Vec::new(),
        order: 0,
        groups: 0,
    };
    for i in 0..functions.len() {
        if walk.state[i].order == 0 {
            walk.visit(i, 1)?;
        }
    }
    let (state, groups) = (walk.state, walk.groups);
    let mut report = Vec::new();
    let mut roots = Vec::new();
    let mut facts = Vec::new();
    let detailed = goal == Goal::Facts || probing || session.is_some();
    for (i, f) in functions.iter().enumerate() {
        let s = state[i];
        let plain = |p: &Param| p.mode == Mode::Value && !matches!(p.ty, Ty::Named(_) | Ty::Unit);
        let root = match goal {
            Goal::Probe => {
                s.effects == 0 && f.name != "main" && !f.generic() && f.params.iter().all(plain)
            }
            _ => testing || f.name == "main",
        };
        if root && f.test == testing {
            roots.push(i);
        }
        if detailed {
            facts.push(Fact {
                name: f.label(&records),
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
                    Mode::Read => format!("(ro {})", records.name(p.ty)),
                    Mode::Write => format!("(rw {})", records.name(p.ty)),
                    Mode::List => format!("(list {})", records.name(p.ty)),
                    Mode::Dict => "dict".into(),
                    Mode::Value => records.name(p.ty),
                };
                json!({"name":p.name,"type":ty})
            })
            .collect::<Vec<_>>();
        let mut info = json!({"name":f.label(&records),"test":f.test,"result":records.name(f.ret),
            "effects":effects(s.effects),"depth":s.nest,"own_buffer_bytes":bodies[i].buffers});
        info["params"] = Value::Array(params);
        if f.generic() {
            info["generic"] = json!(true);
        }
        if s.group != 0 {
            info["recursive"] = json!(true);
        }
        report.push(info);
    }
    let max = budget.unwrap_or(0x7fff_ffff).min(0x7fff_ffff);
    // If even unreachable declarations fit, a validation with no storage
    // budget needs neither the reachability walk nor a pool layout.
    let quick = matches!(goal, Goal::Validate | Goal::Facts) && !plan_storage;
    let fixed = |b: &Body| b.lists.is_empty() && b.tables == 0;
    let quick = quick && (budget.is_none() || groups == 0 && bodies.iter().all(fixed));
    if quick && bodies.iter().map(|b| b.buffers).sum::<u64>() <= max {
        return Ok(Program {
            facts,
            ..Program::default()
        });
    }
    let has_main = symbols.contains_key("main");
    // A library with no entry point reports the cost of all definitions.
    if !testing && !has_main && !probing {
        roots.extend(
            (0..functions.len()).filter(|&i| !functions[i].test && !functions[i].generic()),
        );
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
    // The largest activation in each group of functions that call each other.
    let mut frames = vec![0; groups as usize + 1];
    let (mut modern, mut own) = (None, 0);
    // The most that memory can grow to, and the addresses to reserve for it.
    let (mut growing, mut space) = (0u64, 0u64);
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
        let group = state[i].group as usize;
        modern = modern.or(bodies[i].modern);
        let (usual, levels) = if group == 0 {
            (ir::GROWTH, 1)
        } else {
            (ir::LOCAL, ir::NEST)
        };
        for list in &bodies[i].lists {
            let most = list.unwrap_or(usual);
            growing = growing.saturating_add(most * levels);
            space = space.saturating_add(ir::region(most) * levels);
        }
        let tables = bodies[i].tables * ir::TABLE.iter().sum::<u64>();
        (growing, space) = (growing + tables, space + tables);
        if group != 0 && tables != 0 {
            return Err(functions[i].span.err(
                "E_LENGTH",
                "a dict in a function that calls itself needs a size, or pass one in",
            ));
        }
        if group != 0 {
            modern = modern.or(Some("recursion"));
            own += bodies[i].buffers;
            if bodies[i].activation > ir::ACTIVATION {
                return Err(functions[i].span.err(
                    "E_LENGTH",
                    "a function that calls itself can hold at most 64 MiB of buffers, pass them in",
                ));
            }
            frames[group] = bodies[i].activation.max(frames[group]);
        } else if bodies[i].buffers != 0 {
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
            || state[i].group != 0 && state[i].effects & OUTPUT != 0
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
    for frame in frames.iter().filter(|n| **n != 0) {
        growing = growing.saturating_add(frame * ir::NEST);
        space = space.saturating_add(ir::region(frame * ir::NEST));
    }
    if space > ir::ARENA {
        let text = "growing memory needs more than 64 TiB of addresses, give lists a limit";
        return Err(Span::default().err("E_LENGTH", text));
    }
    if let Some(limit) = budget
        && bytes.saturating_add(growing) > limit
    {
        let text = format!(
            "memory can grow to {} bytes, limit {limit}",
            bytes + growing
        );
        return Err(Span::default().err("E_BUDGET", text));
    }
    if let Some(limit) = storage_limit
        && storage.saturating_add(growing) > limit
    {
        let text = if growing == 0 {
            format!("buffer storage requires {storage} bytes after reuse, limit {limit}")
        } else {
            format!(
                "storage can grow to {} bytes, limit {limit}",
                storage + growing
            )
        };
        return Err(Span::default().err("E_STORAGE", text));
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
        let level = |i: usize| (state[i].depth, state[i].group);
        let target = ir::build::Target {
            goal,
            compact: storage_limit.is_some() && (crypto || ui || features & (WINDOWS | JSON) != 0),
        };
        // An instance is found by its caller and the position of the call.
        let mut picks = HashMap::default();
        for (i, b) in bodies.iter().enumerate().filter(|_| generic) {
            let calls = b.calls.iter().filter(|c| c.target >= written);
            picks.extend(calls.map(|c| ((i, c.span.start), c.target)));
        }
        let names = (&symbols, &picks);
        ir::build::build(&functions, names, &records, &live, level, &roots, target)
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
        "storage_bytes":storage,"reused_bytes":bytes-own-storage,"byte_sum_ops":byte_sums,
        "byte_find_ops":byte_finds,
        "packed_bool_elements":packed_bits,"byte_count_ops":byte_counts,"batch_ops":batch_ops,
        "max_call_depth":roots.iter().map(|&i|state[i].nest).max().unwrap_or(0)});
    summary["functions"] = Value::Array(report);
    if growing != 0 {
        summary["growing_bytes"] = json!(growing);
    }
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
    if modern.is_some() {
        // Nothing compiles this text, but it identifies the program.
        if let Some((cache, _)) = session {
            publish(cache, bodies);
        }
        return Ok(Program {
            c: format!("{nodes:?}"),
            report: summary,
            tests,
            features,
            crypto,
            ui,
            gui,
            buffered: out_bytes != 0,
            has_main,
            constant,
            modern,
            module,
            roots,
            facts,
        });
    }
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
        modern: None,
        module,
        roots,
        facts,
    })
}
