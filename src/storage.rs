//! Reuse the bytes of buffers whose last use has passed.
use crate::memory::HashMap;
use crate::syntax::{Form, Node};
use std::collections::BTreeMap;

/// Every buffer starts at a multiple of this.
pub const ALIGN: u32 = 16;

/// Free parts of the storage below the top. References are conservative: an
/// entire statement with all its loops, branches and arguments is live if the
/// name occurs anywhere in it. The language cannot store a borrowed view or
/// return one to an enclosing scope.
pub struct Lifetimes<'a> {
    last: HashMap<&'a str, usize>,
    ends: HashMap<usize, Vec<(u32, u32)>>,
    holes: BTreeMap<u32, u32>,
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
            holes: BTreeMap::new(),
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

    /// First fit for `size` bytes, or the space above everything in use.
    /// Nested sequences only ever add above, so nothing live is hit.
    pub fn allocate(&mut self, name: &str, size: u32, top: u32) -> u32 {
        let size = size.next_multiple_of(ALIGN);
        let fits = |&(a, z): &(&u32, &u32)| z - a >= size;
        let start = match self.holes.iter().find(fits) {
            Some((&start, &end)) => {
                self.holes.remove(&start);
                if start + size < end {
                    self.holes.insert(start + size, end);
                }
                start
            }
            None => top.next_multiple_of(ALIGN),
        };
        let block = (start, start + size);
        self.ends.entry(self.last[name]).or_default().push(block);
        start
    }

    /// Free what statement `i` used last. Returns the new top.
    pub fn expire(&mut self, i: usize, mut top: u32) -> u32 {
        for (mut start, mut end) in self.ends.remove(&i).unwrap_or_default() {
            if let Some((&prev, &limit)) = self.holes.range(..start).next_back()
                && limit == start
            {
                self.holes.remove(&prev);
                start = prev;
            }
            if let Some(limit) = self.holes.remove(&end) {
                end = limit;
            }
            if end >= top {
                top = start;
            } else {
                self.holes.insert(start, end);
            }
        }
        top
    }
}
