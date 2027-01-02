use crate::check::{Body, Instances, Thread, check};
use crate::ir;
use crate::json::{Map, Value, json};
use crate::memory::{HashMap, HashSet};
use crate::syntax::{Node, Result, Span};
use crate::types::*;

#[derive(Default)]
pub struct Program {
    pub report: Value,
    pub tests: Vec<String>,
    pub ui: bool,
    /// Whether it opens no console.
    pub gui: bool,
    /// Whether it uses services that only Windows has.
    pub windows: bool,
    pub buffered: bool,
    pub has_main: bool,
    /// Whether it only writes, so that its result can be known in advance.
    pub closed: bool,
    pub module: Option<std::result::Result<ir::Module, ir::build::Unsupported>>,
    /// Entry functions, in source order for tests.
    pub roots: Vec<usize>,
    pub facts: Vec<Fact>,
}

/// A program in the plain form. It has one entry and no tests.
pub fn plain(src: &str) -> Result<Program> {
    let module = ir::build::plain::compile(&crate::plain::parse(src)?)?;
    let storage = u64::from(module.storage);
    let report = json!({"buffer_bytes":0,"tests":[],"max_call_depth":0,"storage_bytes":storage,
        "output_buffer_bytes":OUTPUT_BUFFER,"static_bytes":storage + OUTPUT_BUFFER,"functions":[]});
    Ok(Program {
        report,
        buffered: true,
        has_main: true,
        closed: !module.reads() && !module.takes(),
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
    /// A function that the program declares or imports, not one of its own.
    pub foreign: bool,
}

/// Static storage of a program that buffers its output.
const OUTPUT_BUFFER: u64 = 8192;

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
            crate::memory::sort_by(&mut members, usize::cmp);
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
            s.scratch |= code[i].buffers + code[i].tables + code[i].heap != 0;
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
            if call.thread == Thread::Worker && (child.effects != 0 || child.scratch) {
                return Err(span.err(
                    "E_EFFECT",
                    "workers require pure functions without static buffers",
                ));
            }
            if call.thread == Thread::Part
                && child.effects & (INPUT | OUTPUT | ARGS | UI | TASK) != 0
            {
                let text = "parts cannot read, print, use arguments or windows, or start parts";
                return Err(span.err("E_EFFECT", text));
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
// Keep the previous session readable until the whole request has succeeded.
type Update<'a> = (&'a mut Session, Option<(&'a Session, usize)>);

pub fn compile(
    nodes: &[Node],
    goal: Goal,
    budget: Option<u64>,
    storage_limit: Option<u64>,
) -> Result<Program> {
    compile_inner(
        nodes,
        goal,
        budget,
        storage_limit,
        None,
        crate::driver::linux_x64("host"),
    )
}
// Patch is only supplied for a single body edit with an identical signature
// in the same slot. Every call edge and resource policy is rechecked.
pub fn compile_inner(
    nodes: &[Node],
    goal: Goal,
    budget: Option<u64>,
    storage_limit: Option<u64>,
    session: Option<Update<'_>>,
    linux: bool,
) -> Result<Program> {
    let library = crate::modules::library(nodes, linux)?;
    let expanded = crate::expand::expand(nodes)?;
    let nodes = expanded.as_deref().unwrap_or(nodes);
    let mut records = crate::records::Records::default();
    let mut modules = Vec::new();
    for (name, nodes) in &library {
        modules.push((Some(*name), nodes.split_at(records.add(nodes)?)));
    }
    records.foreign = records.items.len();
    let (head, nodes) = nodes.split_at(records.add(nodes)?);
    modules.insert(0, (None, (head, &[])));
    let testing = matches!(goal, Goal::Test | Goal::Run(true));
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
                native: None,
                module: None,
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
    // Declared and imported functions follow those of the program.
    for (module, (head, body)) in &modules {
        let from = functions.len();
        for n in head
            .iter()
            .filter(|n| matches!(n.call(), Ok(("extern", _))))
        {
            Function::natives(n, &records, *module, &mut functions)?;
        }
        for n in body.iter() {
            let f = Function::parse(n, &records)?;
            functions.push(Function {
                module: *module,
                ..f
            });
        }
        for (i, f) in functions.iter().enumerate().skip(from) {
            if let Some(old) = symbols.insert(f.name, i) {
                let text = match module {
                    Some(m) => format!("'{}' is a function of {m}, choose another name", f.name),
                    None => format!("duplicate function '{}'", f.name),
                };
                let first: &Function = &functions[old];
                let span = if module.is_some() { first.span } else { f.span };
                return Err(span.err("E_DUP", text));
            }
        }
    }
    if functions.is_empty() {
        return Err(Span::default().err("E_TOP", "expected a statement, fn or test"));
    }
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
            && let Some((_, Some((cache, changed)))) = session.as_ref()
            && *changed != i
            && let Some(old) = cache.bodies.get(i)
            && !old.calls.iter().any(|c| c.target == *changed)
        {
            let mut b = old.clone();
            for c in &mut b.calls {
                c.span.start = c.span.start - cache.starts[i] + functions[i].span.start;
                c.span.end = c.span.end - cache.starts[i] + functions[i].span.start;
            }
            for (at, _) in &mut b.sites {
                *at = *at - cache.starts[i] + functions[i].span.start;
            }
            reused += 1;
            return Ok(b);
        }
        check(i, &records, functions, &symbols, instances).map_err(|mut e| {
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
            if let Some(m) = functions[i].module {
                let text = crate::modules::text(m, linux).to_owned();
                e.place = Some(Box::new((m.to_owned(), text)));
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
                first.more.push(*e);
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
    let editing = session.is_some();
    let detailed = goal == Goal::Facts || probing || editing;
    for (i, f) in functions.iter().enumerate() {
        let s = state[i];
        let plain = |p: &Param| p.mode == Mode::Value && (p.ty.numeric() || p.ty == Ty::Bool);
        let root = match goal {
            Goal::Probe => {
                let own = f.module.is_none() && f.native.is_none();
                own && s.effects == 0
                    && f.ret.object().is_none()
                    && f.name != "main"
                    && !f.generic()
                    && f.params.iter().all(plain)
            }
            _ => testing || f.name == "main",
        };
        if root && f.test == testing {
            roots.push(i);
        }
        let foreign = f.module.is_some() || f.native.is_some();
        if detailed {
            facts.push(Fact {
                foreign,
                name: f.label(&records),
                test: f.test,
                effects: s.effects,
                buffers: bodies[i].buffers,
            });
        }
        if brief || foreign {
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
                    Mode::Map => format!("(dict {})", records.name(p.ty)),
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
    let quick = matches!(goal, Goal::Validate | Goal::Facts) && storage_limit.is_none();
    let fixed = |b: &Body| b.lists.is_empty() && b.tables == 0 && b.heap == 0;
    // Recursive frames and growing memory have limits even without a budget.
    let quick = quick && groups == 0 && bodies.iter().all(fixed);
    let save = |bodies| {
        if let Some((cache, _)) = session {
            cache.bodies = bodies;
            cache.starts = functions.iter().map(|f| f.span.start).collect();
        }
    };
    if quick && bodies.iter().map(|b| b.buffers).sum::<u64>() <= max {
        save(bodies);
        return Ok(Program {
            facts,
            ..Program::default()
        });
    }
    let has_main = symbols.contains_key("main");
    // A library with no entry point reports the cost of all definitions.
    if !testing && !has_main && !probing {
        roots.extend(
            (0..functions.len())
                .filter(|&i| !functions[i].test && !functions[i].generic())
                .filter(|&i| functions[i].module.is_none()),
        );
    }
    let mut live = vec![false; functions.len()];
    let mut pending = roots.clone();
    let (mut bytes, mut uses, mut used, mut repeats) = (0, 0, 0, false);
    // The largest activation in each group of functions that call each other.
    let mut frames = vec![0; groups as usize + 1];
    // The most that memory can grow to, and the addresses to reserve for it.
    let (mut growing, mut space) = (0u64, 0u64);
    let mut heap = ir::build::Heap::default();
    while let Some(i) = pending.pop() {
        if live[i] {
            continue;
        }
        live[i] = true;
        bytes += bodies[i].buffers;
        let group = state[i].group as usize;
        let (usual, levels) = if group == 0 {
            (ir::GROWTH, 1)
        } else {
            (ir::LOCAL, ir::NEST)
        };
        heap.bytes = heap.bytes.saturating_add(bodies[i].heap * levels);
        if group == 0 {
            for &(at, ty) in &bodies[i].sites {
                heap.sites.insert((i, at), heap.fixed);
                heap.fixed += records.block(ty);
            }
        }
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
            if bodies[i].activation > ir::ACTIVATION {
                return Err(functions[i].span.err(
                    "E_LENGTH",
                    "a function that calls itself can hold at most 64 MiB of buffers, pass them in",
                ));
            }
            frames[group] = bodies[i].activation.max(frames[group]);
        }
        uses |= bodies[i].uses;
        used |= bodies[i].effects;
        let writes = |k: usize| state[k].effects & OUTPUT != 0;
        let mut calls = bodies[i].calls.iter().filter(|c| c.repeated);
        repeats |= bodies[i].repeats || group != 0 && writes(i) || calls.any(|c| writes(c.target));
        pending.extend(bodies[i].calls.iter().map(|call| call.target));
    }
    if bytes > max {
        return Err(Span::default().err(
            "E_BUDGET",
            format!("declared buffers require {bytes} bytes, limit {max}"),
        ));
    }
    for frame in frames.iter().filter(|n| **n != 0) {
        growing = growing.saturating_add(frame * ir::NEST);
        space = space.saturating_add(ir::region(frame * ir::NEST));
    }
    if heap.bytes != 0 {
        growing = growing.saturating_add(heap.bytes);
        space = space.saturating_add(ir::region(heap.bytes));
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
    let wanted = !matches!(goal, Goal::Validate | Goal::Facts) || storage_limit.is_some();
    let module = (wanted && !roots.is_empty()).then(|| {
        let level = |i: usize| (state[i].depth, state[i].group);
        // An instance is found by its caller and the position of the call.
        let mut picks = HashMap::default();
        for (i, b) in bodies.iter().enumerate().filter(|_| generic) {
            let calls = b.calls.iter().filter(|c| c.target >= written);
            picks.extend(calls.map(|c| ((i, c.span.start), c.target)));
        }
        let names = (&symbols, &picks);
        ir::build::build(
            &functions,
            names,
            &records,
            (&live, heap),
            level,
            &roots,
            goal,
        )
    });
    let checking = matches!(goal, Goal::Check | Goal::Validate | Goal::Facts);
    let module = match module {
        Some(Err(u)) if checking => return Err(u.error("E_BACKEND")),
        other => other,
    };
    let storage = match &module {
        Some(Ok(m)) => m.storage.into(),
        _ => 0,
    };
    if let Some(limit) = storage_limit
        && growing.saturating_add(storage) > limit
    {
        let text = if growing == 0 {
            format!("buffer storage requires {storage} bytes after reuse, limit {limit}")
        } else {
            let most = growing.saturating_add(storage);
            format!("storage can grow to {most} bytes, limit {limit}")
        };
        return Err(Span::default().err("E_STORAGE", text));
    }
    save(bodies);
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
    let ui = used & UI != 0;
    let room = storage + OUTPUT_BUFFER <= storage_limit.unwrap_or(u64::MAX);
    let buffered = repeats && !ui && uses & THREADS == 0 && room;
    let output = if buffered { OUTPUT_BUFFER } else { 0 };
    let gui = ui && used & (INPUT | OUTPUT) == 0;
    let mut summary = json!({"buffer_bytes":bytes,"storage_bytes":storage,
        "output_buffer_bytes":output,"static_bytes":storage + output,"tests":tests,
        "max_call_depth":roots.iter().map(|&i| state[i].nest).max().unwrap_or(0)});
    summary["functions"] = Value::Array(report);
    if growing != 0 {
        summary["growing_bytes"] = json!(growing);
    }
    if ui || uses & CRYPTO != 0 {
        summary["uses_crypto"] = json!(uses & CRYPTO != 0);
        summary["uses_ui"] = json!(ui);
        summary["subsystem"] = json!(if gui { "windows" } else { "console" });
    }
    let mut libraries = Map::new();
    for (f, _) in functions.iter().zip(&live).filter(|(_, live)| **live) {
        if let Some(n) = &f.native {
            let names = libraries.slot(n.library.to_owned());
            if names.is_null() {
                *names = json!([]);
            }
            if let Value::Array(names) = names {
                names.push(json!(n.symbol));
            }
        }
    }
    if !libraries.is_empty() {
        summary["libraries"] = Value::Object(libraries);
    }
    if editing {
        summary["reused_functions"] = json!(reused);
        summary["checked_functions"] = json!(functions.len() - reused);
    }
    Ok(Program {
        report: summary,
        tests,
        ui,
        gui,
        windows: ui || uses & SYSTEM != 0,
        buffered,
        has_main,
        closed: used & !OUTPUT == 0,
        module,
        roots,
        facts,
    })
}
