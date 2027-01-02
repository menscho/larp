//! JSON Lines protocol with one optional in-memory document for an agent's
//! generate, check, run and repair loop. Programs run only in the bounded
//! evaluator. This interface never opens files or starts processes.
use crate::{
    driver::io_error,
    failure,
    ir::eval,
    json::{self, Map, Value, json},
    program::{self, Fact, Goal, Program},
    syntax::{self, Node, Result, Span},
    types,
};
use std::io::{self, BufRead, Write};

#[derive(Default)]
struct Document {
    source: String,
    items: Vec<Item>,
    cache: program::Session,
    rejected: Option<String>,
    budget: Option<u64>,
    storage: Option<u64>,
    facts: Vec<Fact>,
    /// The last applied request and its reply, so a retry is harmless.
    last: Option<(String, Value)>,
}
impl Document {
    fn function(&self, name: &str) -> Option<(usize, &Item)> {
        self.items
            .iter()
            .filter(|item| matches!(item.key(), Some((Class::Fn | Class::Test, _))))
            .enumerate()
            .find(|(_, item)| item.key() == Some((Class::Fn, name)))
    }

    // A single replacement can introduce arbitrary forms. Check the actual
    // boundaries and signature in the new parse before reusing any body.
    fn changed(&self, next: &Self, names: &[String]) -> Option<usize> {
        let [name] = names else { return None };
        let (i, old) = self.function(name)?;
        let (j, new) = next.function(name)?;
        // A script split around the edit cannot relocate all calls by one shift.
        if i != j
            || self
                .items
                .iter()
                .any(|a| a.def.is_none() && a.span.start < old.span.start)
        {
            return None;
        }
        (old.head != 0
            && old.head == new.head
            && self.source[..old.head as usize] == next.source[..new.head as usize]
            && self.source[old.span.end as usize..] == next.source[new.span.end as usize..])
            .then_some(i)
    }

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
    ("find", &["id", "op", "text", "from", "limit", "base"]),
    ("close", &["id", "op"]),
    (
        "run",
        &[
            "id",
            "op",
            "source",
            "run",
            "cases",
            "max_bytes",
            "max_storage",
        ],
    ),
    (
        "open",
        &[
            "id",
            "op",
            "source",
            "reply",
            "run",
            "cases",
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
            "cases",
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
const RUN: &[&str] = &["stdin", "args", "tests", "fuel", "max_output", "encoding"];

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

// Retain only the top-level index, in source order. The syntax tree borrows
// the source text and is discarded after every compilation.
struct Item {
    span: Span,
    def: Option<(Class, String)>,
    head: u32,
}
impl Item {
    fn key(&self) -> Option<(Class, &str)> {
        self.def.as_ref().map(|(c, name)| (*c, name.as_str()))
    }

    fn index(forms: &[Node]) -> Vec<Self> {
        let mut items: Vec<_> = forms
            .iter()
            .map(|n| Self {
                span: n.span,
                def: definition(n).map(|(c, name)| (c, name.to_owned())),
                head: match n.call() {
                    Ok(("fn", [_, _, result, ..])) => result.span.end,
                    _ => 0,
                },
            })
            .collect();
        if !items.is_sorted_by_key(|i| i.span.start) {
            crate::memory::sort_by(&mut items, |a, b| a.span.start.cmp(&b.span.start));
        }
        items
    }
}

/// Apply every edit to a copy. Untouched text keeps its comments and layout.
fn edited(doc: &Document, edits: &[Value]) -> Result<(String, Vec<String>)> {
    let (source, old) = (doc.source.as_str(), &doc.items);
    if edits.iter().any(|e| e.get("replace").is_some()) {
        return replaced(source, old, edits);
    }
    let defs: Vec<_> = old
        .iter()
        .filter_map(|n| Some((n.key()?, n.span)))
        .collect();
    // Runs of statements between definitions.
    let mut script: Vec<(u32, u32)> = Vec::new();
    let mut joined = false;
    for n in old {
        if n.def.is_some() {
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

fn check_base(req: &Value, rev: &str) -> Result<()> {
    if let Some(base) = req.get("base")
        && base.as_str() != Some(rev)
    {
        return Err(failure(
            "E_STALE",
            format!("base is not current, the document is at {rev}"),
        ));
    }
    Ok(())
}

// Bound both the response and the work per match even on one long line.
fn find(doc: &Document, req: &Value) -> Result<Value> {
    let rev = doc.rev();
    check_base(req, &rev)?;
    let src = &doc.source;
    let needle = text(req, "text")?;
    let count = limit(req, "limit")?.unwrap_or(8);
    if !(1..=256).contains(&needle.len()) || !(1..=64).contains(&count) {
        return Err(bad("find needs 1..256 bytes of text and a limit of 1..64"));
    }
    let mut at = limit(req, "from")?.unwrap_or(0) as usize;
    if !src.is_char_boundary(at) {
        return Err(bad("from must be a UTF-8 byte boundary in the document"));
    }
    let mut hits = Vec::new();
    let mut out = json!({"rev":rev});
    let mut line = 1usize;
    let mut scanned = 0;
    while let Some(i) = src[at..].find(needle) {
        let start = at + i;
        if hits.len() == count as usize {
            out["next"] = json!(start);
            break;
        }
        let end = start + needle.len();
        line += memchr::memchr_iter(b'\n', &src.as_bytes()[scanned..start]).count();
        scanned = start;
        let before = src.ceil_char_boundary(start.saturating_sub(80));
        let after = src.floor_char_boundary((end + 80).min(src.len()));
        let a = src[before..start]
            .rfind('\n')
            .map_or(before, |p| before + p + 1);
        let b = src[end..after].find('\n').map_or(after, |p| end + p);
        let b = if b > end && src.as_bytes()[b - 1] == b'\r' {
            b - 1
        } else {
            b
        };
        hits.push(json!({"start":start,"end":end,"line":line,"text":&src[a..b]}));
        // Include overlapping matches, even for multibyte text.
        at = src.ceil_char_boundary(start + 1);
    }
    out["matches"] = Value::Array(hits);
    Ok(out)
}

// Match against the same revision, including comments and whitespace. Finding
// the last match separately catches overlapping matches such as "aa" in "aaa".
fn replaced(source: &str, forms: &[Item], edits: &[Value]) -> Result<(String, Vec<String>)> {
    if edits.len() > 64 {
        return Err(bad("at most 64 replacements per request"));
    }
    let mut changes = Vec::new();
    for edit in edits {
        let pair = edit["replace"].as_array().filter(|a| a.len() == 2);
        let Some((from, to)) = pair.and_then(|a| Some((a[0].as_str()?, a[1].as_str()?))) else {
            return Err(bad("use only {replace:[OLD,NEW]} edits together"));
        };
        known(
            edit.as_object().unwrap(),
            &["replace", "at"],
            "replace edit",
        )?;
        if from.is_empty() {
            return Err(bad("old text must be nonempty"));
        }
        let at = if let Some(at) = limit(edit, "at")? {
            let at = at as usize;
            if !source.get(at..).is_some_and(|s| s.starts_with(from)) {
                return Err(bad("old text does not match at this byte"));
            }
            at
        } else {
            let at = source
                .find(from)
                .ok_or_else(|| bad("replacement text not found"))?;
            if source.rfind(from) != Some(at) {
                return Err(bad("old text occurs more than once, use find and at"));
            }
            at
        };
        changes.push((at, at + from.len(), to));
    }
    crate::memory::sort_by(&mut changes, |a, b| a.0.cmp(&b.0));
    let mut out = String::new();
    let mut at = 0;
    for &(start, end, to) in &changes {
        if start < at {
            return Err(bad("overlapping replacements"));
        }
        out.push_str(&source[at..start]);
        out.push_str(to);
        at = end;
    }
    out.push_str(&source[at..]);
    let mut names = Vec::new();
    for n in forms {
        let i = changes.partition_point(|c| c.1 <= n.span.start as usize);
        if changes.get(i).is_some_and(|c| c.0 < n.span.end as usize) {
            let name = n.key().map_or("script", |d| d.1);
            if name != "script" || !names.iter().any(|s| s == name) {
                names.push(name.to_owned());
            }
        }
    }
    Ok((out, names))
}

struct Run {
    stdin: Vec<u8>,
    args: Vec<String>,
    tests: bool,
    script: bool,
    latin: bool,
    limits: eval::Limits,
}
impl Run {
    fn parse(v: &Value, case: bool) -> Result<Self> {
        let map = v.as_object().ok_or_else(|| bad("run must be an object"))?;
        if case {
            known(
                map,
                &[
                    "stdin",
                    "args",
                    "fuel",
                    "max_output",
                    "encoding",
                    "stdout",
                    "stderr",
                    "exit",
                ],
                "case",
            )?;
        } else {
            known(map, RUN, "the run object")?;
        }
        let latin = match v.get("encoding") {
            None => false,
            Some(e) if e == "utf-8" => false,
            Some(e) if e == "latin-1" => true,
            _ => return Err(bad("encoding must be utf-8 or latin-1")),
        };
        let input = v.get("stdin").map(|_| text(v, "stdin")).transpose()?;
        let stdin = bytes(input.unwrap_or_default(), latin)?;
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
        let base = eval::Limits::default();
        Ok(Self {
            stdin,
            args,
            tests,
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

fn bytes(s: &str, latin: bool) -> Result<Vec<u8>> {
    if !latin {
        return Ok(s.as_bytes().to_vec());
    }
    s.chars()
        .map(|c| u8::try_from(c).map_err(|_| bad("latin-1 takes U+0000 to U+00FF")))
        .collect()
}

/// Compile once for the batch. Compare the bytes before any lossy UTF-8 conversion.
fn cases(p: Program, list: &Value) -> Result<Value> {
    let list = list
        .as_array()
        .filter(|a| (1..=64).contains(&a.len()))
        .ok_or_else(|| bad("cases needs 1 to 64 examples"))?;
    let mut inputs = Vec::new();
    for v in list {
        let run = Run::parse(v, true)?;
        let stdout = bytes(text(v, "stdout")?, run.latin)?;
        let stderr = bytes(
            v.get("stderr")
                .map(|_| text(v, "stderr"))
                .transpose()?
                .unwrap_or(""),
            run.latin,
        )?;
        let exit =
            u32::try_from(limit(v, "exit")?.unwrap_or(0)).map_err(|_| bad("exit must fit u32"))?;
        inputs.push((run, stdout, stderr, exit));
    }
    if !p.has_main {
        return Err(failure("E_MAIN", "cases need top-level statements or main"));
    }
    let m = p.module.unwrap().map_err(|u| u.error("E_CASE"))?;
    let mut left = 10_000_000_000;
    for (i, (mut run, out, err, exit)) in inputs.into_iter().enumerate() {
        run.limits.fuel = run.limits.fuel.min(left);
        let o = eval::run(&m, m.entry, &run.stdin, &run.args, &run.limits);
        left = left.saturating_sub(o.steps);
        let fail = |why: String| failure("E_CASE", format!("case {}: {why}", i + 1));
        if o.end != eval::End::Exit(exit as i32) {
            return Err(fail(format!(
                "expected exit {exit}, got {:?}, stderr {:?}",
                o.end,
                String::from_utf8_lossy(&o.err[..o.err.len().min(80)])
            )));
        }
        for (stream, want, got) in [("stdout", out, o.out), ("stderr", err, o.err)] {
            if want != got {
                let at = want.iter().zip(&got).take_while(|(a, b)| a == b).count();
                let sample = |s: &[u8]| run.show(&s[at..s.len().min(at + 48)]);
                return Err(fail(format!(
                    "{stream} byte {at}, expected {}, got {}",
                    sample(&want),
                    sample(&got)
                )));
            }
        }
    }
    Ok(json!({"passed":list.len()}))
}

/// Point a runtime trap at the source line it came from.
fn trap(err: &[u8], source: &str) -> Option<Value> {
    let last = std::str::from_utf8(err).ok()?.trim_end().lines().last()?;
    let (code, at) = last.split_once('@')?;
    let at: u32 = at.parse().ok()?;
    if !code.starts_with("R_") {
        return None;
    }
    let e = here(at).err("R_TRAP", "").json(source);
    Some(
        json!({"code":code,"start":at,"line":e["line"],"column":e["column"],
        "text":line(source, at as usize)}),
    )
}
fn here(at: u32) -> syntax::Span {
    syntax::Span { start: at, end: at }
}
/// The source line around a byte position, shortened for one glance.
fn line(source: &str, at: usize) -> String {
    let at = source.floor_char_boundary(at.min(source.len()));
    let start = source[..at].rfind('\n').map_or(0, |i| i + 1);
    let stop = source[at..].find('\n').map_or(source.len(), |i| at + i);
    let from = source.ceil_char_boundary(at.saturating_sub(80).max(start));
    let to = source.floor_char_boundary((at + 80).min(stop));
    source[from..to].trim().to_owned()
}

/// Evaluate a compiled program. Each test starts from a fresh state, so one
/// failure does not hide the next.
fn execute(
    source: &str,
    forms: &[Node],
    run: &Run,
    budget: Option<u64>,
    storage: Option<u64>,
) -> Result<Value> {
    let mut out = json!({});
    if run.script {
        let p = program::compile(forms, Goal::Run(false), budget, storage)?;
        if !p.has_main {
            return Err(failure(
                "E_MAIN",
                "nothing to run, add top-level statements or main",
            ));
        }
        out = match p.module.unwrap() {
            Ok(m) => {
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
        let p = program::compile(forms, Goal::Run(true), budget, storage)?;
        out["tests"] = match p.module {
            None => json!({"passed":0,"failed":[]}),
            Some(Err(u)) => json!({"status":"declined","op":u.op,"at":u.at}),
            Some(Ok(m)) => {
                let mut failed = Vec::new();
                for (name, f) in p.tests.iter().zip(&p.roots) {
                    let o = eval::run(&m, *f as u32, &[], &[], &run.limits);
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
                json!({"passed":p.tests.len() - failed.len(),"failed":failed})
            }
        };
    }
    Ok(out)
}

fn requested(req: &Value) -> Result<Option<Run>> {
    if req.get("run").is_some() && req.get("cases").is_some() {
        return Err(bad("use either run or cases"));
    }
    req.get("run").map(|v| Run::parse(v, false)).transpose()
}

fn brief(req: &Value, default: bool) -> Result<bool> {
    match req.get("reply").map(Value::as_str) {
        None => Ok(default),
        Some(Some("brief")) => Ok(true),
        Some(Some("full")) => Ok(false),
        _ => Err(bad("reply must be brief or full")),
    }
}

// Build the next document in isolation. For a brief batch the evaluator's
// compilation also supplies the facts. Storage limits require a native layout.
fn prepare(
    next: &mut Document,
    req: &Value,
    before: Option<(&Document, &[String])>,
) -> Result<Value> {
    let run = requested(req)?;
    let brief = brief(req, req["op"].as_str() == Some("apply"))?;
    let diff = flag(req, "diff")?.unwrap_or(false);
    let forms = syntax::parse(&next.source)?;
    next.items = Item::index(&forms);
    let reuse = before.and_then(|(old, names)| Some((&old.cache, old.changed(next, names)?)));
    let list = req.get("cases");
    let batch = brief && list.is_some() && next.storage.is_none();
    let goal = if batch {
        Goal::Run(false)
    } else if brief {
        Goal::Facts
    } else {
        Goal::Check
    };
    let mut p = program::compile_inner(
        &forms,
        goal,
        next.budget,
        next.storage,
        Some((&mut next.cache, reuse)),
        crate::driver::linux_x64("host"),
    )?;
    next.facts = std::mem::take(&mut p.facts);
    let mut r = if brief {
        match before {
            Some((old, _)) => delta(&old.facts, &next.facts),
            None => json!({"functions":next.facts.iter().filter(|f| !f.foreign).count()}),
        }
    } else {
        let mut r = std::mem::take(&mut p.report);
        r["source_bytes"] = json!(next.source.len());
        r
    };
    if let Some(list) = list {
        let program = if batch {
            p
        } else {
            program::compile(&forms, Goal::Run(false), next.budget, next.storage)?
        };
        r["cases"] = cases(program, list)?;
    }
    if let Some(run) = run {
        r["run"] = execute(&next.source, &forms, &run, next.budget, next.storage)?;
    }
    if diff && let Some((old, changed)) = before {
        r["diff"] = crate::observe::diff(&syntax::parse(&old.source)?, &forms, Some(changed))?;
    }
    r["rev"] = json!(next.rev());
    Ok(r)
}

fn apply(doc: &mut Document, req: &Value) -> Result<Value> {
    let edits = req["edits"]
        .as_array()
        .ok_or_else(|| bad("edits must be an array"))?;
    let mut key = req.clone();
    if let Some(m) = key.as_object_mut() {
        m.remove("id");
    }
    let key = key.to_string();
    if req.get("base").is_some() {
        if let Some((last, reply)) = &doc.last
            && *last == key
        {
            return Ok(reply.clone());
        }
        check_base(req, &doc.rev())?;
    } else if edits.iter().any(|e| e.get("at").is_some()) {
        return Err(bad("a replacement with at needs a base revision"));
    }
    let budget = limit(req, "max_bytes")?.or(doc.budget);
    let storage = limit(req, "max_storage")?.or(doc.storage);
    let (candidate, changed) = edited(doc, edits)?;
    let mut next = Document {
        source: candidate,
        budget,
        storage,
        ..Document::default()
    };
    let mut r = match prepare(&mut next, req, Some((doc, &changed))) {
        Ok(p) => p,
        Err(e) => {
            doc.rejected = Some(next.source);
            return Err(e);
        }
    };
    if !changed.is_empty() {
        r["changed"] = json!(&changed);
    }
    next.last = Some((key, r.clone()));
    *doc = next;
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
    let source = text(req, "source")?;
    let budget = limit(req, "max_bytes")?;
    let storage = limit(req, "max_storage")?;
    let mut next = Document {
        source: source.to_owned(),
        budget,
        storage,
        ..Document::default()
    };
    let r = prepare(&mut next, req, None)?;
    *doc = next;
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

/// Replace one existing function and return the full report.
fn patch(doc: &mut Document, req: &Value) -> Result<Value> {
    let source = text(req, "source")?;
    let replacement = syntax::parse(source)?;
    let [new] = replacement.as_slice() else {
        return Err(bad("patch needs exactly one function, use apply for more"));
    };
    let ("fn", [id, _, _, ..]) = new.call()? else {
        return Err(bad(
            "patch needs a function definition, use apply for others",
        ));
    };
    let name = id.name()?;
    let (_, prior) = doc
        .function(name)
        .ok_or_else(|| bad("open a program containing this function first"))?;
    let mut candidate = doc.source.clone();
    candidate.replace_range(
        prior.span.start as usize..prior.span.end as usize,
        &source[new.span.start as usize..new.span.end as usize],
    );
    let mut next = Document {
        source: candidate,
        budget: limit(req, "max_bytes")?.or(doc.budget),
        storage: limit(req, "max_storage")?.or(doc.storage),
        ..Document::default()
    };
    match prepare(&mut next, req, Some((doc, &[name.to_owned()]))) {
        Ok(r) => {
            *doc = next;
            Ok(r)
        }
        Err(e) => {
            doc.rejected = Some(next.source);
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
        "find" => return find(doc, req),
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
            let run = requested(req)?;
            let own = req.get("source").is_some();
            let source = if own {
                text(req, "source")?
            } else {
                &doc.source
            };
            let budget = limit(req, "max_bytes")?.or(doc.budget.filter(|_| !own));
            let storage = limit(req, "max_storage")?.or(doc.storage.filter(|_| !own));
            let forms = syntax::parse(source)?;
            if let Some(list) = req.get("cases") {
                return cases(
                    program::compile(&forms, Goal::Run(false), budget, storage)?,
                    list,
                );
            }
            let run = match run {
                Some(r) => r,
                None => Run::parse(&json!({}), false)?,
            };
            return execute(source, &forms, &run, budget, storage);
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
            let source = if req
                .is_some_and(|r| r["op"].as_str() == Some("run") && r.get("source").is_none())
            {
                &doc.source
            } else {
                rejected.as_deref().unwrap_or(src)
            };
            for (i, mut diag) in crate::diagnose::all(&err, source).into_iter().enumerate() {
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
