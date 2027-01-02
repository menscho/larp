//! Explicit local source imports, flattened in dependency order, once per
//! canonical path. `(import "std/...")` stays in the text and names a module
//! of the built-in library, which `program.rs` compiles along.
use crate::{
    driver::io_error,
    failure,
    json::{Value, json},
    syntax::{self, Error, Form, Node, Result, Span},
};
use std::{
    io::Read,
    path::{Path, PathBuf},
};
/// The built-in library, in the order in which modules may use each other.
const LIBRARY: &[(&str, &str)] = &[
    (
        "std/time",
        concat!(
            include_str!("../std/time.larp"),
            "\n",
            include_str!("../std/dates.larp")
        ),
    ),
    (
        "std/file",
        concat!(
            include_str!("../std/file.larp"),
            "\n",
            include_str!("../std/read_all.larp")
        ),
    ),
    ("std/net", include_str!("../std/net.larp")),
    (
        "std/http",
        concat!(
            include_str!("../std/http.larp"),
            "\n",
            include_str!("../std/http_server.larp"),
            "\n",
            include_str!("../std/http_client.larp")
        ),
    ),
    ("std/sql", include_str!("../std/sql.larp")),
    ("std/text", include_str!("../std/text.larp")),
    ("std/collections", include_str!("../std/collections.larp")),
    ("std/csv", include_str!("../std/csv.larp")),
    ("std/json", include_str!("../std/json.larp")),
    ("std/process", include_str!("../std/process.larp")),
    #[cfg(test)]
    ("std/handle", tests::HANDLE),
];

/// The name of a module that a form imports from the built-in library.
fn standard<'a>(n: &'a Node) -> Option<(&'a str, Span)> {
    match n.call() {
        Ok(("import", [file])) => match &file.form {
            Form::Text(s) if s.starts_with("std/") && !s.ends_with(".larp") => Some((s, file.span)),
            _ => None,
        },
        _ => None,
    }
}

/// The source of a module.
pub fn text(name: &str, linux: bool) -> &'static str {
    if linux {
        match name {
            "std/net" => return include_str!("../std/linux/net.larp"),
            "std/http" => {
                return concat!(
                    include_str!("../std/linux/http.larp"),
                    "\n",
                    include_str!("../std/http_server.larp")
                );
            }
            "std/file" => {
                return concat!(
                    include_str!("../std/linux/file.larp"),
                    "\n",
                    include_str!("../std/read_all.larp")
                );
            }
            "std/time" => {
                return concat!(
                    include_str!("../std/linux/time.larp"),
                    "\n",
                    include_str!("../std/dates.larp")
                );
            }
            _ => {}
        }
    }
    LIBRARY.iter().find(|m| m.0 == name).map_or("", |m| m.1)
}

/// The module that defines a function, if the program does not import it.
pub fn offers(name: &str) -> Option<&'static str> {
    let head = format!("(fn {name} ");
    LIBRARY.iter().find(|m| m.1.contains(&head)).map(|m| m.0)
}

/// The modules that a program uses, each after those that it uses itself.
pub fn library(nodes: &[Node], linux: bool) -> Result<Vec<(&'static str, Vec<Node<'static>>)>> {
    let mut wanted = [false; LIBRARY.len()];
    let want = |wanted: &mut [bool], nodes: &[Node]| -> Result<()> {
        let imports = |n: &&Node| matches!(n.call(), Ok(("import", _)));
        for n in nodes.iter().filter(imports) {
            let (name, span) = standard(n).ok_or_else(|| {
                let text = "use a source file to resolve local imports";
                n.span.err("E_IMPORT", text)
            })?;
            let k = LIBRARY.iter().position(|m| m.0 == name).ok_or_else(|| {
                let all: Vec<_> = LIBRARY.iter().map(|m| m.0).collect();
                let text = format!("no module '{name}', use {}", all.join(", "));
                span.err("E_IMPORT", text)
            })?;
            wanted[k] = true;
        }
        Ok(())
    };
    want(&mut wanted, nodes)?;
    let mut out = Vec::new();
    for k in (0..LIBRARY.len()).rev().filter(|_| !nodes.is_empty()) {
        if wanted[k] {
            let name = LIBRARY[k].0;
            let source = text(name, linux);
            let nodes = syntax::parse(source)?;
            want(&mut wanted, &nodes)?;
            out.push((name, crate::expand::expand(&nodes)?.unwrap_or(nodes)));
        }
    }
    out.reverse();
    Ok(out)
}

/// Where each part of the combined source came from.
#[derive(Default)]
pub struct Sources {
    files: Vec<(String, String)>,
    /// Start in the combined text, file and start in that file.
    pieces: Vec<(usize, usize, usize)>,
}
impl Sources {
    /// Point a diagnostic at the file that holds the text.
    pub fn locate(&self, diag: &mut Value) {
        let place = |v: &Value| {
            let at = v.as_u64()? as usize;
            let k = self.pieces.partition_point(|p| p.0 <= at).checked_sub(1)?;
            let (start, file, from) = self.pieces[k];
            Some((file, at - start + from))
        };
        let Some((file, start)) = place(&diag["start"]) else {
            return;
        };
        let shift = |v: &mut Value| {
            for key in ["start", "end"] {
                if let Some((k, at)) = place(&v[key])
                    && k == file
                {
                    v[key] = json!(at);
                }
            }
        };
        shift(diag);
        if let Some(fix) = diag.get("fix") {
            // A replacement may only touch one contiguous piece of one file.
            let range = |key: &str| {
                let at = fix[key].as_u64()? as usize;
                let k = self.pieces.partition_point(|p| p.0 <= at).checked_sub(1)?;
                Some((k, self.pieces[k].1))
            };
            if fix["start"].as_u64() == Some(0)
                && fix["end"].as_u64() == Some(0)
                && fix["replacement"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("(import "))
            {
                let src = &self.files[file].1;
                let offset = src.len() - src.trim_start_matches('\u{feff}').len();
                diag["fix"]["start"] = json!(offset);
                diag["fix"]["end"] = json!(offset);
            } else if range("start").is_some_and(|(k, f)| f == file && range("end") == Some((k, f)))
            {
                shift(&mut diag["fix"]);
            } else {
                diag.as_object_mut().unwrap().remove("fix");
            }
        }
        let (name, text) = &self.files[file];
        let (line, column) = syntax::position(text, start);
        diag["line"] = json!(line);
        diag["column"] = json!(column);
        // The first file is the entry, which needs no mention.
        if file != 0 {
            diag["file"] = json!(name);
        }
    }
}

#[derive(Default)]
struct Loader {
    // Import depth is capped at 32 and the sorted file list at 256.
    active: Vec<PathBuf>,
    seen: Vec<PathBuf>,
    output: String,
    bytes: usize,
    sources: Sources,
}
impl Loader {
    fn add(&mut self, root: &Path, path: &Path, source: &str, entry: bool) -> Result<()> {
        self.file(root, path, source, entry)
            .map_err(|mut e: Error| {
                if !entry && e.place.is_none() {
                    // Positions count from the first form, after any byte order mark.
                    let mark = source.len() - source.trim_start_matches('\u{feff}').len();
                    e.span.start += mark as u32;
                    e.span.end += mark as u32;
                    e.place = Some(Box::new((show(path), source.to_owned())));
                }
                e
            })
    }
    fn file(&mut self, root: &Path, path: &Path, source: &str, entry: bool) -> Result<()> {
        if self.active.len() >= 32 || self.seen.len() >= 256 || self.bytes + source.len() > 4 << 20
        {
            return Err(failure(
                "E_LIMIT",
                "maximum 32 nested imports, 256 files and 4 MiB combined",
            ));
        }
        self.bytes += source.len();
        self.active.push(path.to_owned());
        let at = self.seen.partition_point(|p| p.as_path() < path);
        self.seen.insert(at, path.to_owned());
        let whole = source;
        let source = source.trim_start_matches('\u{feff}');
        let skipped = whole.len() - source.len();
        let forms = syntax::forms(source)?;
        let mut offset = 0;
        let k = self.sources.files.len();
        self.sources.files.push((show(path), whole.to_owned()));
        for node in forms {
            if standard(&node).is_some() {
                continue;
            }
            if let Ok(("import", [file])) = node.call() {
                let Form::Text(s) = &file.form else {
                    return Err(file.span.err("E_IMPORT", "expected a relative .larp path"));
                };
                let child = Path::new(s.as_ref());
                if !child.is_relative() || child.extension().is_none_or(|ext| ext != "larp") {
                    return Err(file.span.err("E_IMPORT", "expected a relative .larp path"));
                }
                let resolved = path
                    .parent()
                    .unwrap()
                    .join(child)
                    .canonicalize()
                    .map_err(|e| file.span.err("E_IO", format!("cannot open {s}: {e}")))?;
                if !resolved.starts_with(root)
                    || !resolved.is_file()
                    || self.active.contains(&resolved)
                {
                    return Err(file
                        .span
                        .err("E_IMPORT", "import cycle or path outside entry directory"));
                }
                if self.seen.binary_search(&resolved).is_err() {
                    let mut contents = String::new();
                    std::fs::File::open(&resolved)
                        .map_err(io_error)?
                        .take((4 << 20) + 1)
                        .read_to_string(&mut contents)
                        .map_err(io_error)?;
                    self.add(root, &resolved, &contents, false)?;
                }
                self.sources
                    .pieces
                    .push((self.output.len(), k, offset + skipped));
                self.output
                    .push_str(&source[offset..node.span.start as usize]);
                offset = node.span.end as usize;
            } else if !entry
                && !matches!(
                    node.call(),
                    Ok(("fn" | "test" | "struct" | "enum" | "result" | "extern", _))
                )
            {
                return Err(node
                    .span
                    .err("E_IMPORT", "a library may contain definitions only"));
            }
        }
        self.sources
            .pieces
            .push((self.output.len(), k, offset + skipped));
        self.output.push_str(&source[offset..]);
        self.output.push('\n');
        self.active.pop();
        Ok(())
    }
}
fn show(path: &Path) -> String {
    let text = path.display().to_string();
    text.strip_prefix(r"\\?\").map_or(text.clone(), Into::into)
}
pub fn expand(file: &str, src: &mut String) -> Result<Option<Sources>> {
    if file == "-"
        || !src.contains("import")
        || !syntax::parse(src)?
            .iter()
            .any(|n| matches!(n.call(), Ok(("import", _))) && standard(n).is_none())
    {
        return Ok(None);
    }
    let path = Path::new(file).canonicalize().map_err(io_error)?;
    let mut loader = Loader::default();
    loader.add(
        path.parent()
            .ok_or_else(|| failure("E_IMPORT", "missing module directory"))?,
        &path,
        src,
        true,
    )?;
    *src = loader.output;
    Ok(Some(loader.sources))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::{Goal, compile};
    pub const HANDLE: &str = "(struct Handle (_at u64) (size u64))
(extern \"kernel32.dll\" (sleep \"Sleep\" ((ms u32)) void))
(fn _close ((h Handle)) u64 (field h _at))
(fn handle_open () Handle (sleep 0) (new Handle 7 8))
(fn handle_at ((h Handle)) u64 (_close h))";

    #[test]
    fn programs_cannot_reach_what_a_module_keeps_to_itself() {
        let code = |body: &str| {
            let source = format!("(import \"std/handle\") {body}");
            let nodes = syntax::parse(&source).unwrap();
            let result = compile(&nodes, Goal::Validate, None, None);
            result.err().map_or("ok", |e| e.code)
        };
        for (body, expected) in [
            ("(print (handle_at (handle_open)))", "ok"),
            ("(print (field (handle_open) size))", "ok"),
            ("(buf hs Handle 2) (put hs 0 (handle_open))", "ok"),
            (
                "(struct Own (_at u64)) (print (field (new Own 1) _at))",
                "ok",
            ),
            ("(fn _own () u64 1) (print (_own))", "ok"),
            ("(sleep 0)", "E_FN"),
            ("(print (_close (handle_open)))", "E_FN"),
            ("(print (handle_at (new Handle 1 2)))", "E_FIELD"),
            ("(print (field (handle_open) _at))", "E_FIELD"),
            ("(var h (handle_open)) (set (field h _at) 1)", "E_FIELD"),
            ("(buf hs Handle 2) (put hs 0 _at 1)", "E_FIELD"),
            ("(buf hs Handle 2) (print (get hs 0 _at))", "E_FIELD"),
        ] {
            assert_eq!(code(body), expected, "{body}");
        }
    }
}
