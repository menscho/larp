//! Plan static storage in units of the actual C element type. At each
//! return depth, at most one function can be active in the acyclic graph.
//! Each parent has strictly greater depth than every function it calls.
use crate::memory::HashMap;
use crate::{
    syntax::{Form, Node},
    types::Ty,
};
use std::collections::BTreeMap;
use std::fmt::Write as _;

const TYPES: [Ty; 10] = [
    Ty::U(8),
    Ty::U(16),
    Ty::U(32),
    Ty::U(64),
    Ty::I(8),
    Ty::I(16),
    Ty::I(32),
    Ty::I(64),
    Ty::F(32),
    Ty::F(64),
];

#[derive(Clone, Copy, Default)]
pub struct Layout([u32; TYPES.len()]);

/// Free intervals per C element type. References are conservative: an entire
/// statement (including all loop iterations, branches, slices and argument
/// evaluation) is live if the name occurs anywhere in it. The language
/// cannot store a borrowed view or return one to an enclosing scope.
pub struct Lifetimes<'a> {
    last: HashMap<&'a str, usize>,
    ends: HashMap<usize, Vec<(usize, u32, u32)>>,
    holes: [BTreeMap<u32, u32>; TYPES.len()],
}

/// The buffer or dict name below any number of slices.
fn viewed<'a>(n: &'a Node<'a>) -> Option<&'a str> {
    match n.call() {
        Ok(("slice" | "key" | "word" | "part", [source, ..])) => {
            source.atom().ok().or_else(|| viewed(source))
        }
        _ => None,
    }
}

impl<'a> Lifetimes<'a> {
    pub fn new(nodes: &'a [Node<'a>], first: usize) -> Self {
        let mut last = HashMap::default();
        let mut views = HashMap::default();
        for (i, node) in nodes.iter().enumerate().skip(first) {
            if let Ok(("buf", [id, _, _]) | ("dict", [id, _, ..])) = node.call()
                && let Ok(name) = id.atom()
            {
                last.insert(name, i);
            }
            Self::note(&mut last, &mut views, node, i);
        }
        Self {
            last,
            ends: HashMap::default(),
            holes: Default::default(),
        }
    }

    /// `views` maps a named slice to every buffer it may stand for. Names can
    /// repeat in separate scopes, so the list only ever grows.
    fn note(
        last: &mut HashMap<&'a str, usize>,
        views: &mut HashMap<&'a str, Vec<&'a str>>,
        n: &'a Node<'a>,
        i: usize,
    ) {
        match &n.form {
            Form::List(items) => {
                if let [head, id, init] = items.as_ref()
                    && head.is("let")
                    && let Ok(name) = id.atom()
                {
                    let roots = match crate::types::choices(init) {
                        Some(choices) => choices.into_iter().filter_map(viewed).collect(),
                        None => Vec::from_iter(viewed(init)),
                    };
                    views.entry(name).or_default().extend(roots);
                }
                for item in items.iter() {
                    Self::note(last, views, item, i);
                }
            }
            Form::Atom(name) if views.is_empty() => {
                if let Some(end) = last.get_mut(*name) {
                    *end = i;
                }
            }
            Form::Atom(name) => {
                let mut pending = vec![*name];
                let mut seen = Vec::new();
                while let Some(name) = pending.pop() {
                    if let Some(end) = last.get_mut(name) {
                        *end = i;
                    }
                    if let Some(roots) = views.get(name)
                        && !seen.contains(&name)
                    {
                        seen.push(name);
                        pending.extend(roots);
                    }
                }
            }
            Form::Text(_) => {}
        }
    }

    pub fn last_at(&self, name: &str, index: usize) -> bool {
        self.last.get(name) == Some(&index)
    }

    // First fit within this sequence. Nested sequences use their own
    // high-water mark, so no reference can borrow a live parent's space.
    pub fn allocate(
        &mut self,
        name: &str,
        ty: Ty,
        size: u32,
        active: &mut Layout,
        peak: &mut Layout,
    ) -> (u32, bool) {
        let k = TYPES.iter().position(|t| *t == ty).unwrap();
        let free = &mut self.holes[k];
        let (start, reused) =
            if let Some((&start, &end)) = free.iter().find(|&(&a, &z)| z - a >= size) {
                free.remove(&start);
                if start + size < end {
                    free.insert(start + size, end);
                }
                (start, true)
            } else {
                active.reserve(peak, ty, size)
            };
        self.ends
            .entry(self.last[name])
            .or_default()
            .push((k, start, start + size));
        (start, reused)
    }

    pub fn expire(&mut self, i: usize, active: &mut Layout) {
        let Some(blocks) = self.ends.remove(&i) else {
            return;
        };
        for (k, mut start, mut end) in blocks {
            let free = &mut self.holes[k];
            if let Some((&prev, &limit)) = free.range(..start).next_back()
                && limit == start
            {
                free.remove(&prev);
                start = prev;
            }
            if let Some(limit) = free.remove(&end) {
                end = limit;
            }
            if end == active.0[k] {
                active.0[k] = start;
            } else {
                free.insert(start, end);
            }
        }
    }
}

impl Layout {
    // Called after the per-function 2 GiB limit has been checked.
    // Packed booleans use unsigned byte storage.
    pub fn reserve(&mut self, peak: &mut Self, ty: Ty, elements: u32) -> (u32, bool) {
        let k = TYPES.iter().position(|t| *t == ty).unwrap();
        let start = self.0[k];
        let reused = start < peak.0[k];
        self.0[k] += elements;
        peak.0[k] = peak.0[k].max(self.0[k]);
        (start, reused)
    }

    pub fn include(&mut self, other: &Self) {
        for (n, &needed) in self.0.iter_mut().zip(&other.0) {
            *n = (*n).max(needed);
        }
    }

    pub fn bytes(&self) -> u64 {
        self.used()
            .map(|(ty, n)| u64::from(n) * u64::from(ty.bits() / 8))
            .sum()
    }

    fn used(&self) -> impl Iterator<Item = (Ty, u32)> {
        TYPES.into_iter().zip(self.0).filter(|(_, n)| *n != 0)
    }

    pub fn declare(&self, out: &mut String, depth: usize) {
        for (ty, n) in self.used() {
            writeln!(out, "static {} pool{depth}_{ty}[{n}];", ty.c()).unwrap();
        }
    }

    pub fn aliases(&self, out: &mut String, index: usize, depth: usize) {
        for (ty, _) in self.used() {
            writeln!(out, "#define store{index}_{ty} pool{depth}_{ty}").unwrap();
        }
    }
}
