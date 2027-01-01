//! Explicit local source imports. Flatten in dependency order, once per canonical path.
use crate::{
    driver::io_error,
    failure,
    json::{Value, json},
    syntax::{self, Error, Form, Result},
};
use std::{
    io::Read,
    path::{Path, PathBuf},
};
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
        if !diag["fix"].is_null() {
            shift(&mut diag["fix"]);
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
                    Ok(("fn" | "test" | "struct" | "enum" | "result", _))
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
            .any(|n| matches!(n.call(), Ok(("import", _))))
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
