//! The compiler. `start.rs` is the program around it.
mod advisor;
mod agent;
mod check;
mod diagnose;
mod driver;
mod elf;
mod expand;
mod ir;
mod json;
mod link;
mod macho;
mod memory;
mod modules;
mod observe;
mod plain;
mod program;
mod records;
mod storage;
mod syntax;
mod temp;
mod types;

use crate::json::{Map, Value, json};
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
};
use syntax::{Error, Result, Span};

#[global_allocator]
static HEAP: memory::Heap = memory::Heap;

const HELP: &str = concat!(
    "larp ",
    env!("CARGO_PKG_VERSION"),
    r#"   Native compiler for .larp
  larp doc [NAME]                       the language on one page, or one operation
  larp optimize FILE [--json]           report applied optimizations and suggestions
  larp gentests FILE                    record what pure functions return as tests
  larp diff OLD NEW [--json]            compare pure functions on sample inputs
  larp spec                             machine-readable language contract
  larp serve                            JSON Lines checks on stdin and stdout
  larp check FILE [--json]              validate types, effects and buffers
  larp fix FILE [--write] [--all] [--json]  apply verified compiler fixes
  larp compact FILE                     print canonical compact source
  larp build FILE [-o EXE] [--json]     build a native executable
  larp run FILE [-- ARG...]             run at once with inherited stdio and status
  larp eval FILE [-- ARG...]            run in the portable evaluator
  larp test FILE [--json]               run embedded tests and report every failure

  --backend auto|fast|direct   auto embeds the output of a short program without
                   input, fast never does, direct requires it
  --target host|linux-x64|linux-arm64|macos-x64|macos-arm64|wasm32-wasi   build target
  --timeout-ms N   stop a run or test after N milliseconds
  --max-output N   enforce a stdout byte limit on generated programs
  --max-bytes N    reject more than N bytes of declared, reachable buffers
  --max-storage N  cap buffer storage after reuse of disjoint lifetimes
  --fresh          write the output even if it would not change
  --native         use all instructions of this computer's CPU
  FILE may be - for source from stdin. Builds default to out/<name>."#
);

#[derive(Default)]
struct Options {
    cmd: String,
    file: String,
    /// The earlier version in a comparison.
    other: String,
    output: Option<PathBuf>,
    json: bool,
    budget: Option<u64>,
    storage: Option<u64>,
    native: bool,
    fresh: bool,
    write: bool,
    all_fixes: bool,
    target: String,
    backend: String,
    /// Arguments for the program after `--`.
    args: Vec<String>,
    timeout: Option<u64>,
    max_output: Option<u64>,
}

#[cold]
#[inline(never)]
fn failure(code: &'static str, text: impl Into<String>) -> Error {
    Span::default().err(code, text)
}

fn parse_args(args: Vec<String>) -> Result<Options> {
    let mut opt = Options {
        target: "host".into(),
        backend: "auto".into(),
        ..Default::default()
    };
    let mut it = args.into_iter();
    let invalid = |s: &str| failure("E_CLI", s);
    while let Some(s) = it.next() {
        match s.as_str() {
            "-h" | "--help" | "help" => {
                opt.cmd = "help".into();
                return Ok(opt);
            }
            "-V" | "--version" | "version" => {
                opt.cmd = "version".into();
                return Ok(opt);
            }
            "--json" => opt.json = true,
            "--native" => opt.native = true,
            "--fresh" => opt.fresh = true,
            "--write" => opt.write = true,
            "--all" => opt.all_fixes = true,
            "--target" => {
                opt.target = it
                    .next()
                    .filter(|v| v == "host" || driver::TARGETS.contains(&v.as_str()))
                    .ok_or_else(|| invalid("unknown target"))?;
            }
            "--backend" => {
                opt.backend = it
                    .next()
                    .filter(|v| matches!(v.as_str(), "auto" | "fast" | "direct"))
                    .ok_or_else(|| invalid("expected auto, fast or direct"))?
            }
            "--" => {
                opt.args.extend(it.by_ref());
                if !matches!(opt.cmd.as_str(), "run" | "eval") {
                    return Err(invalid("program arguments require run or eval"));
                }
            }
            "-o" => opt.output = Some(it.next().ok_or_else(|| invalid("-o needs a path"))?.into()),
            "--max-bytes" | "--max-storage" | "--timeout-ms" | "--max-output" => {
                let n = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| invalid(&format!("{s} needs an unsigned integer")))?;
                if s == "--timeout-ms" {
                    opt.timeout = Some(n);
                } else if s == "--max-output" {
                    opt.max_output = Some(n);
                } else if s == "--max-bytes" {
                    opt.budget = Some(n);
                } else {
                    opt.storage = Some(n);
                }
            }
            _ if s.starts_with('-') && s != "-" => {
                return Err(invalid(&format!("unknown option '{s}'")));
            }
            _ if opt.cmd.is_empty() => opt.cmd = s,
            _ if opt.file.is_empty() => opt.file = s,
            _ if opt.cmd == "diff" && opt.other.is_empty() => opt.other = s,
            _ => return Err(invalid("expected a single source file")),
        }
    }
    if opt.cmd.is_empty() {
        opt.cmd = "help".into();
        return Ok(opt);
    }
    if !matches!(
        opt.cmd.as_str(),
        "doc"
            | "optimize"
            | "gentests"
            | "diff"
            | "spec"
            | "serve"
            | "check"
            | "fix"
            | "build"
            | "run"
            | "eval"
            | "compact"
            | "test"
    ) {
        return Err(invalid("unknown command, use larp --help"));
    }
    if opt.cmd == "diff" {
        if opt.other.is_empty() {
            return Err(invalid("diff needs OLD and NEW"));
        }
        std::mem::swap(&mut opt.file, &mut opt.other);
    }
    let takes_file = !matches!(opt.cmd.as_str(), "spec" | "serve");
    if takes_file && opt.file.is_empty() && opt.cmd != "doc" {
        return Err(invalid("missing FILE"));
    }
    if !takes_file && !opt.file.is_empty() {
        return Err(invalid("this command takes no FILE"));
    }
    if opt.cmd != "build" && opt.output.is_some() {
        return Err(invalid("-o requires build"));
    }
    if opt.cmd != "build" && (opt.fresh || opt.native) {
        return Err(invalid("--fresh and --native require build"));
    }
    if opt.json && matches!(opt.cmd.as_str(), "run" | "compact") {
        return Err(invalid("--json supports check, build, test and spec"));
    }
    if opt.timeout.is_some() && !matches!(opt.cmd.as_str(), "run" | "test") {
        return Err(invalid("--timeout-ms requires run or test"));
    }
    if opt.target != "host" && (opt.cmd != "build" || opt.native) {
        return Err(invalid("cross targets require build without --native"));
    }
    Ok(opt)
}

fn read_source(path: &str) -> Result<String> {
    let file: Box<dyn Read> = if path == "-" {
        Box::new(io::stdin())
    } else {
        Box::new(fs::File::open(path).map_err(driver::io_error)?)
    };
    let mut src = String::new();
    file.take(4 * 1024 * 1024 + 1)
        .read_to_string(&mut src)
        .map_err(driver::io_error)?;
    Ok(src)
}

fn report(opt: &Options, mut value: Value, text: &str) {
    if opt.json {
        value["ok"] = json!(true);
        value["file"] = json!(opt.file);
        value["version"] = json!(env!("CARGO_PKG_VERSION"));
        println!("{value}");
    } else {
        println!("{text}");
    }
}

/// Output appears when the program ends, since it runs from a byte buffer.
fn evaluate(p: program::Program, args: &[String]) -> Result<i32> {
    use ir::eval::{End, Limits, run};
    if !p.has_main {
        return Err(failure(
            "E_MAIN",
            "expected top-level statements or (fn main () i32 ...)",
        ));
    }
    let m = p.module.unwrap().map_err(|u| u.error("E_EVAL"))?;
    // A program that reads nothing must not wait for the end of a terminal.
    let mut input = Vec::new();
    if m.reads() {
        io::stdin()
            .read_to_end(&mut input)
            .map_err(driver::io_error)?;
    }
    let limits = Limits {
        fuel: 10_000_000_000,
        output: 64 << 20,
        ..Limits::default()
    };
    let o = run(&m, m.entry, &input, args, &limits);
    io::Write::write_all(&mut io::stdout(), &o.out).map_err(driver::io_error)?;
    io::Write::write_all(&mut io::stderr(), &o.err).map_err(driver::io_error)?;
    match o.end {
        End::Exit(status) => Ok(status),
        End::Native(k) => {
            let native = &m.natives[k as usize];
            let (library, name) = native.parts();
            let text = format!("the evaluator cannot call {name} in {library}, use larp run");
            Err(native.span().err("E_EVAL", text))
        }
        _ => Err(failure(
            "E_EVAL",
            "the evaluator reached its work, output or memory limit, use larp run",
        )),
    }
}

/// Show where pure functions of two source files disagree.
fn compare(opt: &Options, new: &[syntax::Node]) -> Result<i32> {
    program::compile(new, program::Goal::Validate, opt.budget, opt.storage)?;
    let mut text = read_source(&opt.other)?;
    let old = modules::expand(&opt.other, &mut text)
        .and_then(|_| syntax::parse(&text))
        .and_then(|old| {
            program::compile(&old, program::Goal::Validate, None, None)?;
            observe::diff(&old, new, None)
        });
    let found = old.map_err(|e| {
        let text = format!("{} does not compile: {} {}", opt.other, e.code, e.message);
        failure("E_DIFF", text)
    })?;
    let list = found.as_object().into_iter().flat_map(Map::iter);
    let changed = list.clone().any(|(_, r)| r.get("old").is_some());
    if opt.json {
        report(opt, json!({"functions":found}), "");
        return Ok(changed.into());
    }
    for (name, r) in list {
        let s = |key: &str| r[key].as_str().unwrap_or_default();
        if r.get("old").is_some() {
            let args = r["args"].as_array().into_iter().flatten();
            let args: String = args
                .map(|a| format!(" {}", a.as_str().unwrap_or_default()))
                .collect();
            println!(
                "{name}  differs on {} of {} inputs: ({name}{args}) was {}, now {}",
                r["differ"],
                r["inputs"],
                s("old"),
                s("new")
            );
        } else if r.get("same").is_some() {
            println!("{name}  same on {} inputs", r["same"]);
        } else {
            println!("{name}  not compared, {}", s("skipped"));
        }
    }
    Ok(changed.into())
}

/// Apply verified compiler fixes iteratively until the file checks cleanly.
fn auto_fix(opt: &Options, initial: &str) -> Result<i32> {
    let mut text = initial.to_owned();
    let mut applied = Vec::new();
    for _ in 0..16 {
        let mut expanded = text.clone();
        let mut sources = None;
        let res = modules::expand(&opt.file, &mut expanded).and_then(|map| {
            sources = map;
            let nodes = syntax::parse(&expanded)?;
            program::compile_inner(
                &nodes,
                program::Goal::Check,
                opt.budget,
                opt.storage,
                None,
                driver::linux_x64(&opt.target),
            )
        });
        match res {
            Ok(_) => {
                if opt.write && opt.file != "-" && !applied.is_empty() {
                    let path = Path::new(&opt.file);
                    let dir = path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new("."));
                    temp::Temp::file(dir, text.as_bytes())
                        .and_then(|t| t.persist(path))
                        .map_err(driver::io_error)?;
                }
                if opt.json {
                    report(
                        opt,
                        json!({"ok":true,"file":opt.file,"fixes":applied,"source":text}),
                        "",
                    );
                } else if opt.write && opt.file != "-" {
                    let s = if applied.len() == 1 { "" } else { "s" };
                    println!("fixed {} ({} edit{s})", opt.file, applied.len());
                } else {
                    print!("{text}");
                }
                return Ok(0);
            }
            Err(e) => {
                if e.place.is_some() {
                    return Err(e);
                }
                let mut found = diagnose::all(&e, &expanded);
                if let Some(sources) = sources {
                    for d in &mut found {
                        sources.locate(d);
                    }
                }
                let Some((diag, fix)) = found.iter().find_map(|d| {
                    if d.get("file").is_some() {
                        return None;
                    }
                    let f = d.get("fix")?.as_object()?;
                    let review = f
                        .get("requires_review")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    (!review || opt.all_fixes).then_some((d, f))
                }) else {
                    if opt.json {
                        println!(
                            "{}",
                            json!({"ok":false,"file":opt.file,"fixes":applied,
                            "diagnostics":found,"source":text,"version":env!("CARGO_PKG_VERSION")})
                        );
                        return Ok(1);
                    }
                    show_errors(&found, &opt.file);
                    return Ok(1);
                };
                let (Some(start), Some(end), Some(rep)) = (
                    fix.get("start").and_then(Value::as_u64),
                    fix.get("end").and_then(Value::as_u64),
                    fix.get("replacement").and_then(Value::as_str),
                ) else {
                    return Err(e);
                };
                let (start, end) = (start as usize, end as usize);
                if start > end
                    || end > text.len()
                    || !text.is_char_boundary(start)
                    || !text.is_char_boundary(end)
                {
                    return Err(e);
                }
                let before = text[start..end].to_owned();
                text.replace_range(start..end, rep);
                applied.push(json!({
                    "code": diag["code"].as_str().unwrap_or_default(),
                    "start": start,
                    "end": end,
                    "before": before,
                    "replacement": rep,
                }));
            }
        }
    }
    Err(failure("E_FIX", "reached fix limit without converging"))
}

/// Run the program in this process, which then ends with its status. Returns
/// only if that is not possible.
#[cfg(larp_jit)]
fn launch(image: &link::Image, opt: &Options) {
    if let Some(ms) = opt.timeout {
        let file = opt.file.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            eprintln!("{file}:1:1  E_TIMEOUT  program exceeded {ms} ms");
            std::process::exit(1);
        });
    }
    let _ = ir::jit::run(image, &opt.args);
}

/// Run tests in the evaluator and report every failure. None when a test
/// needs more than it offers.
fn check_tests(p: &program::Program, opt: &Options) -> Option<i32> {
    use ir::eval::{End, Limits, run};
    let m = p.module.as_ref()?.as_ref().ok()?;
    let limits = Limits {
        fuel: 50_000_000,
        ..Limits::default()
    };
    let mut failures = Vec::new();
    for (name, f) in p.tests.iter().zip(&p.roots) {
        let o = run(m, *f as u32, &[], &[], &limits);
        match o.end {
            End::Exit(1) if o.err.is_empty() => {}
            End::Exit(_) => {
                failures.push((name, String::from_utf8_lossy(&o.err).trim().to_owned()));
            }
            _ => return None,
        }
    }
    let (total, failed) = (p.tests.len(), failures.len());
    if opt.json {
        let first = failures.first();
        let list: Vec<_> = failures
            .iter()
            .map(|(name, error)| json!({"test":name,"error":error}))
            .collect();
        println!(
            "{}",
            json!({"ok":failed == 0,"file":opt.file,"passed":total - failed,"total":total,
            "failed":first.map(|f| f.0),"runtime_error":first.map_or("", |f| f.1.as_str()),
            "failures":list,"tests":p.tests,"version":env!("CARGO_PKG_VERSION")})
        );
    } else {
        for name in p
            .tests
            .iter()
            .filter(|n| !failures.iter().any(|f| f.0 == *n))
        {
            println!("pass  {name}");
        }
        for (name, error) in &failures {
            eprintln!("FAIL  {name}  {error}");
        }
        println!("{}/{total} passed", total - failed);
    }
    Some(i32::from(failed != 0))
}

fn execute(opt: &Options, src: &str) -> Result<i32> {
    match opt.cmd.as_str() {
        "serve" => return agent::serve(),
        "doc" if opt.file.is_empty() => {
            print!("{}", include_str!("../docs/card.md"));
            return Ok(0);
        }
        "doc" if opt.file == "prefix" => {
            print!("{}", include_str!("../docs/prefix.md"));
            return Ok(0);
        }
        "doc" => {
            println!("{}", advisor::doc(&opt.file)?);
            return Ok(0);
        }
        "help" => {
            println!("{HELP}");
            return Ok(0);
        }
        "version" => {
            println!("larp {}", env!("CARGO_PKG_VERSION"));
            return Ok(0);
        }
        "spec" => {
            println!("{}", advisor::SPEC);
            return Ok(0);
        }
        _ => {}
    }
    if plain::is(src) {
        if !matches!(opt.cmd.as_str(), "check" | "eval" | "run" | "build") {
            let text = format!("{} needs a program in the prefix form", opt.cmd);
            return Err(failure("E_PLAIN", text));
        }
        let p = program::plain(src)?;
        return if opt.cmd == "eval" {
            evaluate(p, &opt.args)
        } else {
            finish(opt, p, program::Goal::Build)
        };
    }
    if opt.cmd == "fix" {
        return auto_fix(opt, src);
    }
    let nodes = syntax::parse(src)?;
    if opt.cmd == "diff" {
        return compare(opt, &nodes);
    }
    let goal = match opt.cmd.as_str() {
        "optimize" | "gentests" | "check" => program::Goal::Check,
        "compact" => program::Goal::Validate,
        "test" => program::Goal::Test,
        "eval" => program::Goal::Run(false),
        _ => program::Goal::Build,
    };
    let p = program::compile_inner(
        &nodes,
        goal,
        opt.budget,
        opt.storage,
        None,
        driver::linux_x64(&opt.target),
    )?;
    if opt.cmd == "compact" {
        println!("{}", syntax::compact(&nodes));
        return Ok(0);
    }
    if opt.cmd == "optimize" {
        let r = advisor::optimize(&nodes, p.report);
        if opt.json {
            report(opt, r, "");
        } else {
            println!("{}", r.pretty());
        }
        return Ok(0);
    }
    if opt.cmd == "gentests" {
        let t = observe::gentests(&nodes);
        if opt.json {
            report(opt, json!({"source":t}), "");
        } else {
            print!("{t}");
        }
        return Ok(0);
    }
    drop(nodes);
    if opt.cmd == "eval" {
        return evaluate(p, &opt.args);
    }
    finish(opt, p, goal)
}

/// Report, build or run a checked program.
fn finish(opt: &Options, p: program::Program, goal: program::Goal) -> Result<i32> {
    #[cfg(all(windows, larp_jit))]
    if opt.target == "host"
        && let Some(Ok(m)) = &p.module
    {
        let folder = Path::new(&opt.file).parent().filter(|_| opt.cmd == "run");
        ir::jit::find(&m.natives, folder)?;
    }
    let summary = format!(
        "{} buffer bytes, {} stored, call depth {}, {} tests",
        p.report["buffer_bytes"],
        p.report["storage_bytes"],
        p.report["max_call_depth"],
        p.tests.len()
    );
    match opt.cmd.as_str() {
        "check" => {
            report(opt, p.report, &format!("ok  {summary}"));
            return Ok(0);
        }
        "test" if p.tests.is_empty() => return Err(failure("E_TEST", "no tests defined")),
        "test" => {}
        _ if !p.has_main => {
            return Err(failure(
                "E_MAIN",
                "expected top-level statements or (fn main () i32 ...)",
            ));
        }
        _ => {}
    }
    if opt.cmd == "build" {
        let stem = Path::new(&opt.file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("program");
        let mut dest = opt
            .output
            .clone()
            .unwrap_or_else(|| Path::new("out").join(if stem == "-" { "program" } else { stem }));
        if opt.target == "wasm32-wasi" && opt.output.is_none() {
            dest.set_extension("wasm");
        }
        if opt.target != "host" && opt.target != "wasm32-wasi" && opt.output.is_none() {
            dest.set_extension(&opt.target);
        }
        if cfg!(windows)
            && opt.target == "host"
            && !dest
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        {
            dest.as_mut_os_string().push(".exe");
        }
        if dest.exists()
            && (fs::canonicalize(&dest).ok() == fs::canonicalize(&opt.file).ok()
                || fs::canonicalize(&dest).ok()
                    == env::current_exe().and_then(fs::canonicalize).ok())
        {
            return Err(failure(
                "E_OUTPUT",
                "refusing to overwrite source or compiler",
            ));
        }
        let (bytes, reused, backend) = driver::build(&p, &dest, opt)?;
        let mut data = p.report;
        data["target"] = json!(opt.target);
        data["backend"] = json!(backend);
        data["up_to_date"] = json!(reused);
        data["output"] = json!(dest.to_string_lossy());
        data["binary_bytes"] = json!(bytes);
        let status = if reused { "up to date  " } else { "" };
        report(
            opt,
            data,
            &format!("{status}{}  {bytes} bytes  {summary}", dest.display()),
        );
        return Ok(0);
    }
    if goal == program::Goal::Test
        && let Some(status) = check_tests(&p, opt)
    {
        return Ok(status);
    }
    // A window needs the manifest in the resources of a file.
    #[cfg(larp_jit)]
    if goal != program::Goal::Test && !p.ui {
        launch(&driver::generate(&p, opt)?, opt);
    }
    let tmp = temp::Temp::folder(&env::temp_dir()).map_err(driver::io_error)?;
    let dest = tmp
        .path()
        .join(format!("program{}", env::consts::EXE_SUFFIX));
    driver::build(&p, &dest, opt)?;
    let mut cmd = Command::new(dest);
    cmd.args(&opt.args);
    if goal == program::Goal::Test {
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
    }
    let mut child = cmd.spawn().map_err(driver::io_error)?;
    let drain = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.read_to_end(&mut bytes).map(|_| bytes)
        })
    };
    let stdout = child.stdout.take().map(|p| drain(Box::new(p)));
    let stderr = child.stderr.take().map(|p| drain(Box::new(p)));
    if let Some(ms) = opt.timeout {
        let start = std::time::Instant::now();
        while child.try_wait().map_err(driver::io_error)?.is_none() {
            if start.elapsed().as_millis() >= u128::from(ms) {
                let _ = child.kill();
                child.wait().map_err(driver::io_error)?;
                return Err(failure("E_TIMEOUT", format!("program exceeded {ms} ms")));
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    let status = child.wait().map_err(driver::io_error)?;
    if goal != program::Goal::Test {
        return Ok(status.code().unwrap_or(1));
    }
    let out = std::process::Output {
        status,
        stdout: stdout.unwrap().join().unwrap().map_err(driver::io_error)?,
        stderr: stderr.unwrap().join().unwrap().map_err(driver::io_error)?,
    };
    let names = String::from_utf8_lossy(&out.stdout);
    let ran = names.lines().count();
    let passed = ran.saturating_sub(usize::from(!out.status.success()));
    let success = out.status.success() && passed == p.tests.len();
    let failed = if success { None } else { names.lines().last() };
    let msg = String::from_utf8_lossy(&out.stderr);
    if opt.json {
        println!(
            "{}",
            json!({"ok":success,"file":opt.file,"passed":passed,"total":p.tests.len(),
            "failed":failed,"runtime_error":msg.trim(),"tests":p.tests,"version":env!("CARGO_PKG_VERSION")})
        );
    } else {
        for name in names.lines().take(passed) {
            println!("pass  {name}");
        }
        if !success {
            eprintln!("FAIL  {}  {}", failed.unwrap_or("unknown"), msg.trim());
        }
        println!("{passed}/{} passed", p.tests.len());
    }
    Ok(if success { 0 } else { 1 })
}

/// One command line. Returns the exit status.
pub fn run() -> i32 {
    let args: Vec<_> = env::args().skip(1).collect();
    let json_mode = args.iter().any(|a| a == "--json");
    let mut file = String::new();
    let mut src = String::new();
    let mut sources = None;
    let result = parse_args(args).and_then(|opt| {
        file.clone_from(&opt.file);
        if !file.is_empty() && opt.cmd != "doc" {
            src = read_source(&file)?;
            if opt.cmd != "fix" && !plain::is(&src) {
                sources = modules::expand(&file, &mut src)?;
            }
        }
        execute(&opt, &src)
    });
    match result {
        Ok(status) => status,
        Err(e) => {
            let found = if let Some(place) = &e.place {
                let mut found = diagnose::all(&e, &place.1);
                found[0]["file"] = json!(place.0);
                found
            } else {
                let mut found = diagnose::all(&e, &src);
                if let Some(sources) = &sources {
                    found.iter_mut().for_each(|d| sources.locate(d));
                }
                found
            };
            if json_mode {
                println!(
                    "{}",
                    json!({"ok":false,"file":file,"diagnostics":found,"version":env!("CARGO_PKG_VERSION")})
                );
            } else {
                show_errors(&found, &file);
            }
            if e.code == "E_CLI" { 2 } else { 1 }
        }
    }
}

fn show_errors(found: &[Value], file: &str) {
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
