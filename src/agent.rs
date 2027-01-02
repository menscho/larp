//! JSON Lines protocol with one optional in-memory document for an agent's
//! generate, check, run and repair loop. Programs run only in the bounded
//! evaluator. This interface never opens files or starts processes.
use crate::{
    driver::io_error,
    failure,
    ir::eval,
    json::{self, Map, Value, json},
    program::{self, Fact, Goal, Program},
    syntax::{self, Node, Result},
    types,
};
use std::io::{self, BufRead, Write};

#[derive(Default)]
struct Document {
    source: String,
    cache: program::Session,
    rejected: Option<String>,
    budget: Option<u64>,
    storage: Option<u64>,
    facts: Vec<Fact>,
    /// The last applied request and its reply, so a retry is harmless.
    last: Option<(String, Value)>,
}
impl Document {
    /// FNV-1a over the source and its limits. This detects stale edits, not
    /// deliberate collisions.
    fn rev(&self) -> String {
        let limits = format!("{:?}{:?}", self.budget, self.storage);
        let hash = self
            .source
            .bytes()
            .chain(limits.bytes())
            .fold(0xcbf29ce484222325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
            });
        format!("{hash:016x}")
    }
}

const FIELDS: &[(&str, &[&str])] = &[
    ("spec", &["id", "op"]),
    ("doc", &["id", "op", "name"]),
    ("get", &["id", "op", "name"]),
    ("list", &["id", "op"]),
    ("ping", &["id", "op"]),
    ("stats", &["id", "op"]),
    ("find", &["id", "op", "text"]),
    ("snippet", &["id", "op", "name"]),
    ("close", &["id", "op"]),
    (
        "run",
        &["id", "op", "source", "run", "max_bytes", "max_storage"],
    ),
    (
        "open",
        &[
            "id",
            "op",
            "source",
            "reply",
            "run",
            "max_bytes",
            "max_storage",
        ],
    ),
    ("patch", &["id", "op", "source", "max_bytes", "max_storage"]),
    (
        "apply",
        &[
            "id",
            "op",
            "base",
            "edits",
            "diff",
            "reply",
            "run",
            "max_bytes",
            "max_storage",
        ],
    ),
    ("check", PLAIN),
    ("compact", PLAIN),
    ("validate", PLAIN),
    ("optimize", PLAIN),
    ("gentests", PLAIN),
];
const PLAIN: &[&str] = &["id", "op", "source", "max_bytes", "max_storage"];
const RUN: &[&str] = &[
    "stdin",
    "args",
    "tests",
    "fuel",
    "max_output",
    "encoding",
    "filter",
];

#[cold]
#[inline(never)]
fn bad(text: impl Into<String>) -> syntax::Error {
    failure("E_REQUEST", text)
}

/// A misspelled limit must not pass silently as an unlimited request.
fn known(fields: &Map, allowed: &[&str], place: &str) -> Result<()> {
    match fields.keys().find(|k| !allowed.contains(k)) {
        Some(k) => Err(bad(format!(
            "unknown field '{k}' in {place}, use {}",
            allowed.join(", ")
        ))),
        None => Ok(()),
    }
}

fn limit(req: &Value, name: &str) -> Result<Option<u64>> {
    req.get(name)
        .map(|v| {
            v.as_u64()
                .ok_or_else(|| bad(format!("{name} must be an unsigned integer")))
        })
        .transpose()
}

fn text<'a>(req: &'a Value, name: &str) -> Result<&'a str> {
    req[name]
        .as_str()
        .ok_or_else(|| bad(format!("{name} must be a string")))
}

fn snippet(req: &Value) -> Result<Value> {
    let name = text(req, "name")?;
    let v = crate::advisor::doc(name)?;
    let mut r = json!({"name": name});
    if v.get("usage").is_some() {
        if let Some(section) = v.get("section") {
            r["section"] = section.clone();
        }
        r["usage"] = v["usage"].clone();
    } else {
        r["usage"] = v;
    }
    Ok(r)
}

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

fn nearest_spec(name: &str) -> Option<String> {
    let spec = crate::advisor::spec();
    let mut all: Vec<&str> = spec
        .as_object()
        .map(|m| m.keys().collect())
        .unwrap_or_default();
    for section in ["forms", "effects", "report", "modules"] {
        if let Some(m) = spec[section].as_object() {
            all.extend(m.keys());
        }
    }
    if let Some(groups) = spec["operators"].as_object() {
        for (_, group) in groups.iter() {
            if let Some(ops) = group.as_object() {
                all.extend(ops.keys());
                if let Some(names) = ops.get("names").and_then(Value::as_array) {
                    all.extend(names.iter().filter_map(Value::as_str));
                }
            } else if let Some(names) = group.as_array() {
                all.extend(names.iter().filter_map(Value::as_str));
            }
        }
    }
    nearest(name, all.into_iter()).map(str::to_owned)
}

// Definitions live in four namespaces. The script is everything else.
#[derive(PartialEq, Clone, Copy)]
enum Class {
    Type,
    /// A library with its functions, or an imported module.
    Library,
    Fn,
    Test,
}
fn definition<'a>(n: &'a Node) -> Option<(Class, &'a str)> {
    let (op, args) = n.call().ok()?;
    let class = match op {
        "extern" | "import" => {
            return match &args.first()?.form {
                syntax::Form::Text(s) => Some((Class::Library, s)),
                _ => None,
            };
        }
        "struct" | "enum" | "result" => Class::Type,
        "fn" => Class::Fn,
        "test" => Class::Test,
        _ => return None,
    };
    Some((class, args.first()?.name().ok()?))
}

const KINDS: &[&str] = &["fn", "test", "struct", "enum", "result", "extern", "import"];

fn kind_of(class: Class, op: Option<&str>) -> &'static str {
    match (class, op) {
        (Class::Fn, _) => "fn",
        (Class::Test, _) => "test",
        (Class::Library, Some("extern")) => "extern",
        (Class::Library, _) => "import",
        (Class::Type, Some("struct")) => "struct",
        (Class::Type, Some("enum")) => "enum",
        (Class::Type, Some("result")) => "result",
        _ => "definition",
    }
}

/// Apply every edit to a copy. Untouched text keeps its comments and layout.
fn edited(source: &str, edits: &[Value]) -> Result<(String, Vec<String>)> {
    let old = syntax::forms(source)?;
    let defs: Vec<_> = old
        .iter()
        .filter_map(|n| Some((definition(n)?, n.span)))
        .collect();
    // Runs of statements between definitions.
    let mut script: Vec<(u32, u32)> = Vec::new();
    let mut joined = false;
    for n in &old {
        if definition(n).is_some() {
            joined = false;
        } else if let Some(run) = script.last_mut().filter(|_| joined) {
            run.1 = n.span.end;
        } else {
            script.push((n.span.start, n.span.end));
            joined = true;
        }
    }
    let end = source.len() as u32;
    let body = script.first().map_or(end, |run| run.0);
    let first = defs
        .iter()
        .find(|((class, _), _)| matches!(class, Class::Fn | Class::Test))
        .map_or(body, |(_, span)| span.start.min(body));
    let mut changes: Vec<(u32, u32, String)> = Vec::new();
    let mut seen: Vec<(Class, String)> = Vec::new();
    let mut names = Vec::new();
    let mut scripted = false;
    for e in edits {
        let map = e.as_object().filter(|m| m.len() == 1);
        let (kind, value) = map
            .and_then(|m| m.iter().next())
            .and_then(|(k, v)| Some((k, v.as_str()?)))
            .ok_or_else(|| {
                bad("an edit is {\"put\":FORMS}, {\"drop\":NAME} or {\"script\":STATEMENTS}")
            })?;
        let mut claim = |class: Class, name: &str| {
            let key = (class, name.to_owned());
            if seen.contains(&key) {
                return Err(bad(format!("two edits for '{name}' in one request")));
            }
            seen.push(key);
            names.push(name.to_owned());
            Ok(())
        };
        match kind {
            "put" => {
                let forms = syntax::forms(value)?;
                if forms.is_empty() {
                    return Err(bad("put needs at least one definition"));
                }
                for n in &forms {
                    let (class, name) = definition(n).ok_or_else(|| {
                        bad("put takes fn, test, struct, enum, result, extern or import")
                    })?;
                    claim(class, name)?;
                    let text = &value[n.span.start as usize..n.span.end as usize];
                    match defs.iter().find(|(d, _)| *d == (class, name)) {
                        Some((_, span)) => changes.push((span.start, span.end, text.to_owned())),
                        None => {
                            let head = matches!(class, Class::Type | Class::Library);
                            let at = if head { first } else { body };
                            let lead = if at == end && !source.is_empty() && !source.ends_with('\n')
                            {
                                "\n"
                            } else {
                                ""
                            };
                            changes.push((at, at, format!("{lead}{text}\n")));
                        }
                    }
                }
            }
            "drop" => {
                let (test, name) = value
                    .strip_prefix("test ")
                    .map_or((false, value), |n| (true, n));
                let mut found = defs
                    .iter()
                    .filter(|((c, id), _)| *id == name && (!test || *c == Class::Test));
                let ((class, _), span) = *found
                    .next()
                    .ok_or_else(|| bad(format!("nothing named '{name}' to drop")))?;
                if found.next().is_some() {
                    return Err(bad(format!(
                        "'{name}' is ambiguous, use \"test {name}\" for the test"
                    )));
                }
                claim(class, name)?;
                changes.push((span.start, span.end, String::new()));
            }
            "script" => {
                if std::mem::replace(&mut scripted, true) {
                    return Err(bad("two script edits in one request"));
                }
                names.push("script".into());
                let stop = script.first().map_or(end, |run| run.1);
                changes.push((body, stop, value.to_owned()));
                let others = script.iter().skip(1);
                changes.extend(others.map(|run| (run.0, run.1, String::new())));
            }
            _ => {
                return Err(bad(format!(
                    "unknown edit '{kind}', use put, drop or script"
                )));
            }
        }
    }
    // Insertions before the script come ahead of a replacement of it.
    crate::memory::sort_by(&mut changes, |a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    let mut out = String::with_capacity(source.len() + 256);
    let mut at = 0;
    for (start, stop, text) in changes {
        out.push_str(&source[at..start as usize]);
        out.push_str(&text);
        at = stop as usize;
    }
    out.push_str(&source[at..]);
    Ok((out, names))
}

struct Run {
    stdin: Vec<u8>,
    args: Vec<String>,
    tests: bool,
    /// Only tests whose name contains this text.
    filter: Option<String>,
    script: bool,
    latin: bool,
    limits: eval::Limits,
}
impl Run {
    fn parse(v: &Value) -> Result<Self> {
        let map = v.as_object().ok_or_else(|| bad("run must be an object"))?;
        known(map, RUN, "the run object")?;
        let latin = match v.get("encoding") {
            None => false,
            Some(e) if e == "utf-8" => false,
            Some(e) if e == "latin-1" => true,
            _ => return Err(bad("encoding must be utf-8 or latin-1")),
        };
        let input = v.get("stdin").map(|_| text(v, "stdin")).transpose()?;
        let stdin = match input.unwrap_or_default() {
            s if latin => s
                .chars()
                .map(|c| u8::try_from(c).map_err(|_| bad("latin-1 stdin takes U+0000 to U+00FF")))
                .collect::<Result<_>>()?,
            s => s.as_bytes().to_vec(),
        };
        let args = match v.get("args") {
            None => Vec::new(),
            Some(a) => a
                .as_array()
                .and_then(|a| a.iter().map(|s| Some(s.as_str()?.to_owned())).collect())
                .ok_or_else(|| bad("args must be strings"))?,
        };
        let tests = match v.get("tests") {
            None => false,
            Some(b) => b.as_bool().ok_or_else(|| bad("tests must be boolean"))?,
        };
        let filter = match v.get("filter") {
            None => None,
            Some(f) => Some(
                f.as_str()
                    .ok_or_else(|| bad("filter must be a string"))?
                    .to_owned(),
            ),
        };
        if filter.is_some() && !tests {
            return Err(bad("filter needs tests:true"));
        }
        let base = eval::Limits::default();
        Ok(Self {
            stdin,
            args,
            tests,
            filter,
            // Asking only for tests does not run the script.
            script: !tests || input.is_some(),
            latin,
            limits: eval::Limits {
                fuel: limit(v, "fuel")?.unwrap_or(base.fuel).min(10_000_000_000),
                output: limit(v, "max_output")?.unwrap_or(65536).min(16 << 20) as usize,
                ..base
            },
        })
    }

    fn show(&self, bytes: &[u8]) -> Value {
        if self.latin {
            json!(bytes.iter().map(|b| char::from(*b)).collect::<String>())
        } else {
            json!(String::from_utf8_lossy(bytes))
        }
    }

    fn report(&self, o: &eval::Outcome, source: &str) -> Value {
        let mut r = json!({});
        match o.end {
            eval::End::Exit(code) => {
                r["status"] = json!("exited");
                r["exit"] = json!(code as u32);
            }
            eval::End::Fuel => r["status"] = json!("fuel"),
            eval::End::Native(_) => r["status"] = json!("native"),
            eval::End::Output => r["status"] = json!("output"),
            eval::End::Storage => r["status"] = json!("storage"),
        }
        r["stdout"] = self.show(&o.out);
        if !o.err.is_empty() {
            r["stderr"] = self.show(&o.err);
        }
        if let Some(t) = trap(&o.err, source) {
            r["trap"] = t;
        }
        r
    }
}

/// Point a runtime trap at the source line it came from.
fn trap(err: &[u8], source: &str) -> Option<Value> {
    crate::diagnose::trap(err, source)
}
/// The source line around a byte position, shortened for one glance.
fn line(source: &str, at: usize) -> String {
    syntax::line(source, at)
}

/// Evaluate a compiled program. Each test starts from a fresh state, so one
/// failure does not hide the next.
fn execute(
    source: &str,
    run: &Run,
    budget: Option<u64>,
    storage: Option<u64>,
    fast: bool,
) -> Result<Value> {
    let forms = syntax::parse(source)?;
    let mut out = json!({});
    if run.script {
        let p = program::compile(&forms, Goal::Run(false), budget, storage)?;
        if !p.has_main {
            return Err(failure(
                "E_MAIN",
                "nothing to run, add top-level statements or main",
            ));
        }
        out = match p.module.unwrap() {
            Ok(mut m) => {
                // An explicit run may spend the optimizer's time. An edit with
                // a run keeps the fast path of the document.
                if fast {
                    crate::ir::opt::optimize(&mut m);
                }
                let o = eval::run(&m, m.entry, &run.stdin, &run.args, &run.limits);
                let mut r = run.report(&o, source);
                if let eval::End::Native(k) = o.end {
                    r["call"] = json!(m.natives[k as usize].parts().1);
                }
                r
            }
            Err(u) => json!({"status":"declined","op":u.op,"at":u.at}),
        };
    }
    if run.tests {
        let mut p = program::compile(&forms, Goal::Run(true), budget, storage)?;
        // Tests do real work, so optimize them; the document itself is left
        // alone for the next edit.
        if let Some(Ok(m)) = &mut p.module {
            crate::ir::opt::optimize(m);
        }
        out["tests"] = match p.module {
            None => json!({"passed":0,"failed":[]}),
            Some(Err(u)) => json!({"status":"declined","op":u.op,"at":u.at}),
            Some(Ok(m)) => {
                let pick: Vec<usize> = p
                    .tests
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| run.filter.as_ref().is_none_or(|f| n.contains(f.as_str())))
                    .map(|(i, _)| i)
                    .collect();
                let mut failed = Vec::new();
                for &j in &pick {
                    let name = &p.tests[j];
                    let o = eval::run(&m, p.roots[j] as u32, &[], &[], &run.limits);
                    if o.end == eval::End::Exit(1) && o.err.is_empty() {
                        continue;
                    }
                    let mut r = json!({"name":name});
                    match trap(&o.err, source) {
                        Some(t) => r["trap"] = t,
                        None if o.end != eval::End::Exit(0) => {
                            r["status"] = match o.end {
                                eval::End::Exit(code) => json!(format!("exit({code})")),
                                eval::End::Fuel => json!("fuel"),
                                eval::End::Native(_) => json!("native"),
                                eval::End::Output => json!("output"),
                                eval::End::Storage => json!("storage"),
                            }
                        }
                        None => {}
                    }
                    failed.push(r);
                }
                json!({"passed":pick.len() - failed.len(),"failed":failed})
            }
        };
    }
    Ok(out)
}

fn brief(req: &Value, default: bool) -> Result<bool> {
    match req.get("reply").map(Value::as_str) {
        None => Ok(default),
        Some(Some("brief")) => Ok(true),
        Some(Some("full")) => Ok(false),
        _ => Err(bad("reply must be brief or full")),
    }
}

fn apply(doc: &mut Document, req: &Value) -> Result<Value> {
    let run = req.get("run").map(Run::parse).transpose()?;
    let brief = brief(req, true)?;
    let diff = flag(req, "diff")?.unwrap_or(false);
    let edits = req["edits"]
        .as_array()
        .ok_or_else(|| bad("edits must be an array"))?;
    let mut key = req.clone();
    if let Some(m) = key.as_object_mut() {
        m.remove("id");
    }
    let key = key.to_string();
    let rev = doc.rev();
    if let Some(base) = req.get("base") {
        if let Some((last, reply)) = &doc.last
            && *last == key
        {
            return Ok(reply.clone());
        }
        if base.as_str() != Some(&rev) {
            return Err(failure(
                "E_STALE",
                format!("base is not current, the document is at {rev}"),
            ));
        }
    }
    let budget = limit(req, "max_bytes")?.or(doc.budget);
    let storage = limit(req, "max_storage")?.or(doc.storage);
    let (candidate, changed) = edited(&doc.source, edits)?;
    let goal = if brief { Goal::Facts } else { Goal::Check };
    let forms = syntax::parse(&candidate);
    let result = forms.and_then(|forms| program::compile(&forms, goal, budget, storage));
    let Program { report, facts, .. } = match result {
        Ok(p) => p,
        Err(e) => {
            doc.rejected = Some(candidate);
            return Err(e);
        }
    };
    let mut r = if brief {
        delta(&doc.facts, &facts)
    } else {
        report
    };
    if !changed.is_empty() {
        r["changed"] = json!(&changed);
    }
    if diff {
        let (old, new) = (syntax::parse(&doc.source)?, syntax::parse(&candidate)?);
        r["diff"] = crate::observe::diff(&old, &new, Some(&changed))?;
    }
    // Bodies keep no link to earlier revisions, so a later patch starts clean.
    doc.cache = Default::default();
    (doc.source, doc.facts) = (candidate, facts);
    (doc.budget, doc.storage) = (budget, storage);
    r["rev"] = json!(doc.rev());
    if let Some(run) = run {
        r["run"] = execute(&doc.source, &run, budget, storage, false)?;
    }
    doc.last = Some((key, r.clone()));
    Ok(r)
}

/// Report only what an edit changed outside its own text.
fn delta(old: &[Fact], new: &[Fact]) -> Value {
    let mut r = json!({});
    let before: crate::memory::HashMap<_, _> =
        old.iter().map(|f| ((f.test, f.name.as_str()), f)).collect();
    let mut effects = Map::new();
    for f in new.iter().filter(|f| !f.foreign) {
        let past = before
            .get(&(f.test, f.name.as_str()))
            .map_or(0, |f| f.effects);
        if past != f.effects {
            effects.insert(f.name.clone(), json!(types::effects(f.effects)));
        }
    }
    if !effects.is_empty() {
        r["effects"] = Value::Object(effects);
    }
    let bytes = |facts: &[Fact]| {
        facts
            .iter()
            .filter(|f| !f.foreign)
            .map(|f| f.buffers)
            .sum::<u64>()
    };
    if bytes(old) != bytes(new) {
        r["buffer_bytes"] = json!(bytes(new));
    }
    r
}

fn open(doc: &mut Document, req: &Value) -> Result<Value> {
    let run = req.get("run").map(Run::parse).transpose()?;
    let brief = brief(req, false)?;
    let source = text(req, "source")?;
    let budget = limit(req, "max_bytes")?;
    let storage = limit(req, "max_storage")?;
    let forms = syntax::parse(source)?;
    let mut next = Document {
        source: source.to_owned(),
        budget,
        storage,
        ..Document::default()
    };
    let mut r = if brief {
        let p = program::compile(&forms, Goal::Facts, budget, storage)?;
        next.facts = p.facts;
        json!({"functions":next.facts.iter().filter(|f| !f.foreign).count()})
    } else {
        compiled(&forms, &mut next, None)?
    };
    r["rev"] = json!(next.rev());
    *doc = next;
    if let Some(run) = run {
        r["run"] = execute(&doc.source, &run, budget, storage, false)?;
    }
    Ok(r)
}

fn flag(req: &Value, name: &str) -> Result<Option<bool>> {
    req.get(name)
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| bad(format!("{name} must be boolean")))
        })
        .transpose()
}

/// Compile with per-function reuse and a full report.
fn compiled(forms: &[Node], doc: &mut Document, changed: Option<usize>) -> Result<Value> {
    let session = Some((&mut doc.cache, changed));
    let p = program::compile_inner(forms, Goal::Check, doc.budget, doc.storage, session)?;
    let mut r = p.report;
    doc.facts = p.facts;
    r["source_bytes"] = json!(doc.source.len());
    Ok(r)
}

/// Replace one existing function and return the full report.
fn patch(doc: &mut Document, req: &Value) -> Result<Value> {
    let source = text(req, "source")?;
    let old = syntax::parse(&doc.source)?;
    let replacement = syntax::parse(source)?;
    let [new] = replacement.as_slice() else {
        return Err(bad("patch needs exactly one function, use apply for more"));
    };
    let ("fn", [id, _, _, body @ ..]) = new.call()? else {
        return Err(bad(
            "patch needs a function definition, use apply for others",
        ));
    };
    let name = id.name()?;
    let defs = |n: &&Node| matches!(n.call(), Ok(("fn" | "test", _)));
    let (index, prior) = (old.iter().filter(defs))
        .enumerate()
        .find(|(_, n)| matches!(n.call(),Ok(("fn",[a,..])) if a.is(name)))
        .ok_or_else(|| bad("open a program containing this function first"))?;
    let old_head = syntax::compact(&prior.call()?.1[..3]);
    let new_head = syntax::compact(&new.call()?.1[..3]);
    let same = old_head == new_head && !body.is_empty();
    let mut candidate = doc.source.clone();
    candidate.replace_range(
        prior.span.start as usize..prior.span.end as usize,
        &source[new.span.start as usize..new.span.end as usize],
    );
    let mut next = Document {
        source: candidate,
        cache: std::mem::take(&mut doc.cache),
        budget: limit(req, "max_bytes")?.or(doc.budget),
        storage: limit(req, "max_storage")?.or(doc.storage),
        ..Document::default()
    };
    let text = next.source.clone();
    let result = syntax::parse(&text).and_then(|f| compiled(&f, &mut next, same.then_some(index)));
    match result {
        Ok(mut r) => {
            r["rev"] = json!(next.rev());
            *doc = next;
            Ok(r)
        }
        Err(e) => {
            // The cache is only replaced after a successful compilation.
            doc.cache = next.cache;
            doc.rejected = Some(text);
            Err(e)
        }
    }
}

fn inspect(req: &Value, source: &str, doc: &mut Document) -> Result<Value> {
    let map = req
        .as_object()
        .ok_or_else(|| bad("expected a JSON object"))?;
    let op = req.get("op").and_then(Value::as_str).unwrap_or("");
    let (_, allowed) = FIELDS
        .iter()
        .find(|f| f.0 == op)
        .ok_or_else(|| bad("unsupported operation, see spec.serve"))?;
    known(map, allowed, op)?;
    match op {
        "spec" => return Ok(crate::advisor::spec()),
        "doc" => return crate::advisor::doc(req["name"].as_str().unwrap_or("")),
        "ping" => return Ok(json!({"pong":true,"rev":doc.rev()})),
        "stats" => {
            let forms = syntax::parse(&doc.source)?;
            let mut counts = [0u64; KINDS.len()];
            let mut tests = Vec::new();
            let mut statements = 0u64;
            for n in &forms {
                if let Some((class, name)) = definition(n) {
                    let kind = kind_of(class, n.call().ok().map(|c| c.0));
                    if let Some(i) = KINDS.iter().position(|&k| k == kind) {
                        counts[i] += 1;
                    }
                    if class == Class::Test {
                        tests.push(json!(name));
                    }
                } else {
                    statements += 1;
                }
            }
            let mut by_kind = Map::new();
            for (&kind, &count) in KINDS.iter().zip(&counts) {
                by_kind.insert(kind, json!(count));
            }
            let test_count = tests.len();
            return Ok(json!({"source_bytes":doc.source.len(),"rev":doc.rev(),
                "definitions":Value::Object(by_kind),"tests":tests,"test_count":test_count,
                "statements":statements}));
        }
        "find" => {
            let needle = text(req, "text")?;
            let forms = syntax::parse(&doc.source)?;
            let mut definitions = Vec::new();
            let mut tests = Vec::new();
            for n in &forms {
                let Some((class, name)) = definition(n) else {
                    continue;
                };
                if !name.contains(needle) {
                    continue;
                }
                let kind = kind_of(class, n.call().ok().map(|c| c.0));
                let (line, column) = syntax::position(&doc.source, n.span.start as usize);
                definitions.push(json!({"kind":kind,"name":name,"start":n.span.start,
                    "end":n.span.end,"line":line,"column":column}));
                if class == Class::Test {
                    tests.push(json!(name));
                }
            }
            return Ok(json!({"definitions":definitions,"tests":tests}));
        }
        "snippet" => return snippet(req),
        "list" => {
            let forms = syntax::parse(&doc.source)?;
            let mut definitions = Vec::new();
            let mut tests = Vec::new();
            for n in &forms {
                let Some((class, name)) = definition(n) else {
                    continue;
                };
                let kind = kind_of(class, n.call().ok().map(|c| c.0));
                let (line, column) = syntax::position(&doc.source, n.span.start as usize);
                let mut row = json!({"kind":kind,"name":name,"start":n.span.start,
                    "end":n.span.end,"line":line,"column":column});
                if matches!(class, Class::Fn | Class::Test)
                    && let Ok((_, [_, params, ret, ..])) = n.call()
                {
                    row["params"] = json!(syntax::compact(std::slice::from_ref(params)));
                    row["result"] = json!(syntax::compact(std::slice::from_ref(ret)));
                }
                if class == Class::Test {
                    tests.push(json!(name));
                }
                definitions.push(row);
            }
            return Ok(json!({"definitions":definitions,"tests":tests}));
        }
        "get" => {
            let Some(name) = req.get("name") else {
                return Ok(json!({"source":doc.source,"rev":doc.rev()}));
            };
            let forms = syntax::parse(&doc.source)?;
            let found = forms
                .iter()
                .find(|n| definition(n).is_some_and(|d| Some(d.1) == name.as_str()))
                .ok_or_else(|| bad("no definition with this name"))?;
            let text = &doc.source[found.span.start as usize..found.span.end as usize];
            return Ok(json!({"source":text,"rev":doc.rev()}));
        }
        "close" => {
            *doc = Document::default();
            return Ok(Value::Null);
        }
        "open" => return open(doc, req),
        "patch" => return patch(doc, req),
        "apply" => return apply(doc, req),
        "run" => {
            let run = Run::parse(req.get("run").unwrap_or(&json!({})))?;
            let own = req.get("source").is_some();
            let source = if own {
                text(req, "source")?
            } else {
                &doc.source
            };
            let budget = limit(req, "max_bytes")?.or(doc.budget.filter(|_| !own));
            let storage = limit(req, "max_storage")?.or(doc.storage.filter(|_| !own));
            return execute(source, &run, budget, storage, true);
        }
        _ => {}
    }
    text(req, "source")?;
    let budget = limit(req, "max_bytes")?;
    let storage = limit(req, "max_storage")?;
    let forms = syntax::parse(source)?;
    let goal = if op == "validate" {
        Goal::Validate
    } else {
        Goal::Check
    };
    let mut report = program::compile(&forms, goal, budget, storage)?.report;
    if op == "optimize" {
        return Ok(crate::advisor::optimize(&forms, report));
    }
    if op == "gentests" {
        return Ok(json!({"source":crate::observe::gentests(&forms)}));
    }
    if op == "compact" {
        report["source"] = json!(syntax::compact(&forms));
    }
    Ok(report)
}

fn response(bytes: &[u8], encoded: &mut String, doc: &mut Document) {
    let request = std::str::from_utf8(bytes)
        .map_err(|e| e.to_string())
        .and_then(|s| json::parse(s).map_err(|e| e.to_string()));
    let req = request.as_ref().ok();
    let src = req.and_then(|r| r["source"].as_str()).unwrap_or_default();
    let result = match &request {
        Ok(v) => inspect(v, src, doc),
        Err(e) => Err(bad(e.as_str())),
    };
    let id = req.and_then(|r| r.get("id")).unwrap_or(&Value::Null);
    // Write the envelope directly, borrowing the id and moving no JSON trees.
    encoded.push_str("{\"id\":");
    id.write(encoded);
    match result {
        Ok(body) => {
            encoded.push_str(",\"ok\":true");
            if !body.is_null() {
                encoded.push_str(",\"result\":");
                body.write(encoded);
            }
        }
        Err(err) => {
            encoded.push_str(",\"ok\":false,\"diagnostics\":[");
            let rejected = doc.rejected.take();
            let source = rejected.as_deref().unwrap_or(src);
            for (i, mut diag) in crate::diagnose::all(&err, source).into_iter().enumerate() {
                if req.and_then(|r| r["op"].as_str()) == Some("snippet")
                    && diag["code"].as_str() == Some("E_NAME")
                    && let Some(name) = req.and_then(|r| r["name"].as_str())
                    && let Some(near) = nearest_spec(name)
                {
                    diag["similar"] = json!(near);
                    diag["message"] =
                        json!(format!("unknown topic '{name}', did you mean '{near}'?"));
                }
                if rejected.is_some() {
                    // The client never saw this text, so quote the line.
                    let at = diag["start"].as_u64().unwrap_or(0) as usize;
                    diag["offsets"] = json!("candidate");
                    diag["text"] = json!(line(source, at));
                }
                if i > 0 {
                    encoded.push(',');
                }
                diag.write(encoded);
            }
            encoded.push(']');
        }
    }
    encoded.push('}');
}

pub fn serve() -> Result<i32> {
    const LIMIT: usize = 26 * 1024 * 1024;
    let mut input = io::stdin().lock();
    // Coalesce replies that already arrived together. Never wait for the
    // next read with pending responses, including on partial or malformed input.
    let mut output = io::BufWriter::new(io::stdout().lock());
    let mut line = Vec::new();
    let mut encoded = String::new();
    let mut doc = Document::default();
    let mut overflow = false;
    loop {
        let buf = input.fill_buf().map_err(io_error)?;
        let eof = buf.is_empty();
        let end = memchr::memchr(b'\n', buf);
        let n = end.unwrap_or(buf.len());
        overflow |= line.len() + n > LIMIT;
        if !overflow {
            line.extend_from_slice(&buf[..n]);
        }
        let consumed = n + usize::from(end.is_some());
        let drained = consumed == buf.len();
        input.consume(consumed);
        if end.is_some() || eof {
            if overflow {
                writeln!(
                    output,
                    "{}",
                    json!({"id":null,"ok":false,"diagnostics":[
                    failure("E_LIMIT","request exceeds 26 MiB").json("")]})
                )
                .map_err(io_error)?;
            } else if !line.is_empty() || !eof {
                encoded.clear();
                response(&line, &mut encoded, &mut doc);
                encoded.push('\n');
                output.write_all(encoded.as_bytes()).map_err(io_error)?;
                if encoded.capacity() > 262144 {
                    encoded = String::new();
                }
            }
            line.clear();
            if line.capacity() > 262144 {
                line.shrink_to(65536);
            }
            overflow = false;
        }
        if drained {
            output.flush().map_err(io_error)?;
        }
        if eof {
            return Ok(0);
        }
    }
}
