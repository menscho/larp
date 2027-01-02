//! Nominal values. Fields can only refer to earlier types, even through shared handles.
use crate::memory::HashMap;
use crate::{
    syntax::{Node, Result, Span},
    types::*,
};
pub enum Shape {
    Struct(Vec<(String, Ty)>),
    Enum(Vec<String>),
    Result(Ty),
}
#[derive(Clone, Copy)]
pub struct Link {
    pub ty: Ty,
    pub part: usize,
    pub at: u64,
}
#[derive(Default)]
struct Ownership {
    links: Vec<Link>,
    size: u64,
    bytes: u64,
    target: bool,
}

fn register(ty: Ty) -> Ty {
    if ty.object().is_some() { U64 } else { ty }
}

#[derive(Default)]
pub struct Records {
    pub items: Vec<(String, Shape)>,
    ids: HashMap<String, Ty>,
    owners: Vec<Ownership>,
    /// How many types come from modules. They are the first ones.
    pub foreign: usize,
}
impl Records {
    /// Add the types at the front of a program or module. Returns where its
    /// functions and statements begin.
    pub fn add(&mut self, nodes: &[Node]) -> Result<usize> {
        let r = self;
        for (i, node) in nodes.iter().enumerate() {
            let (op, args) = match node.call() {
                Ok((op @ ("struct" | "enum" | "result"), args)) => (op, args),
                Ok(("import" | "extern", _)) => continue,
                _ => return Ok(i),
            };
            let [id, parts @ ..] = args else {
                return Err(node.span.err("E_TYPE", "expected type name and fields"));
            };
            let name = id.name()?;
            if Ty::parse(name).is_some() || r.ids.contains_key(name) || CORE.contains(&name) {
                return Err(id.span.err("E_DUP", "reserved or duplicate type name"));
            }
            if r.items.len() >= 1024 || !(1..=64).contains(&parts.len()) {
                return Err(node.span.err(
                    "E_LIMIT",
                    "maximum 1024 types and 1 to 64 fields or variants",
                ));
            }
            let mut used = crate::memory::HashSet::default();
            let shape = match op {
                "struct" => {
                    let mut fields = Vec::new();
                    for part in parts {
                        let [key, t] = part.list()? else {
                            return Err(part.span.err("E_TYPE", "expected (field type)"));
                        };
                        let field = key.name()?;
                        if !used.insert(field) {
                            return Err(key.span.err("E_DUP", "duplicate field"));
                        }
                        let ty = match t.call() {
                            Ok(("shared", [inner])) => r.handle("shared", r.at(inner)?, t.span)?,
                            Ok(("box", _)) => {
                                return Err(t.span.err(
                                    "E_TYPE",
                                    "a box cannot be copied into a field, use shared",
                                ));
                            }
                            _ => r.value(t)?,
                        };
                        fields.push((field.to_owned(), ty));
                    }
                    Shape::Struct(fields)
                }
                "enum" => {
                    let mut variants = Vec::new();
                    for part in parts {
                        let key = part.name()?;
                        if !used.insert(key) {
                            return Err(part.span.err("E_DUP", "duplicate variant"));
                        }
                        variants.push(key.to_owned());
                    }
                    Shape::Enum(variants)
                }
                _ => {
                    let [t] = parts else {
                        return Err(node.span.err("E_TYPE", "expected (result Name scalar)"));
                    };
                    Shape::Result(r.stored(t)?)
                }
            };
            let t = Ty::Named(r.items.len() as u16);
            r.ids.insert(name.into(), t);
            r.items.push((name.into(), shape));
            // Nested types can double with each level.
            let (parts, size) = r.parts(t);
            if parts.len() > 1024 {
                return Err(id.span.err("E_LIMIT", "maximum 1024 scalars in one value"));
            }
            // Count each field as a possible distinct child, even if some alias.
            let mut owner = Ownership {
                size,
                ..Ownership::default()
            };
            for (part, (ty, at)) in parts.into_iter().enumerate() {
                if let Ty::Shared(k) = ty {
                    r.owners[k as usize].target = true;
                    owner.bytes = owner.bytes.saturating_add(r.owned(ty));
                    owner.links.push(Link { ty, part, at });
                }
            }
            r.owners.push(owner);
        }
        Ok(nodes.len())
    }
    pub fn at(&self, n: &Node) -> Result<Ty> {
        if let Some(t) = self.ids.get(n.atom()?) {
            Ok(*t)
        } else {
            Ty::at(n)
        }
    }
    pub fn handle(&self, op: &str, ty: Ty, span: Span) -> Result<Ty> {
        if let Ty::Named(k) = ty
            && matches!(self.shape(ty), Some(Shape::Struct(_)))
        {
            return Ok(if op == "box" {
                Ty::Box(k)
            } else {
                Ty::Shared(k)
            });
        }
        Err(span.err("E_TYPE", format!("'{op}' requires a struct")))
    }
    pub fn signature(&self, n: &Node) -> Result<Ty> {
        if let Ok((op @ ("box" | "shared"), [t])) = n.call() {
            return self.handle(op, self.at(t)?, n.span);
        }
        self.at(n)
    }
    pub fn block(&self, ty: Ty) -> u64 {
        let (Ty::Box(k) | Ty::Shared(k)) = ty else {
            unreachable!()
        };
        ty.header() + self.owners[k as usize].size.next_multiple_of(8)
    }
    pub fn links(&self, t: Ty) -> &[Link] {
        match t {
            Ty::Named(k) => &self.owners[k as usize].links,
            _ => &[],
        }
    }
    pub fn managed(&self, t: Ty) -> bool {
        t.object().is_some() || !self.links(t).is_empty()
    }
    /// Blocks reachable from one owner, including its own block for a handle.
    pub fn owned(&self, t: Ty) -> u64 {
        match t {
            Ty::Named(k) => self.owners[k as usize].bytes,
            Ty::Shared(k) | Ty::Box(k) => {
                self.block(t).saturating_add(self.owners[k as usize].bytes)
            }
            _ => 0,
        }
    }
    pub fn fixed(&self, t: Ty) -> bool {
        self.links(t.object().unwrap()).is_empty()
            && !matches!(t, Ty::Shared(k) if self.owners[k as usize].target)
    }
    fn value(&self, n: &Node) -> Result<Ty> {
        match self.at(n)? {
            Ty::Unit => Err(n.span.err("E_TYPE", "void cannot be stored")),
            t => Ok(t),
        }
    }
    /// These types may be zeroed or copied without running cleanup.
    pub fn stored(&self, n: &Node) -> Result<Ty> {
        let t = self.value(n)?;
        if !self.links(t).is_empty() {
            return Err(n
                .span
                .err("E_TYPE", "a type with shared fields cannot be stored here"));
        }
        Ok(t)
    }
    pub fn list_item(&self, n: &Node) -> Result<Ty> {
        match n.call() {
            Ok(("shared", [_])) => self.signature(n),
            Ok(("box", _)) => Err(n
                .span
                .err("E_TYPE", "a list can share an object but cannot copy a box")),
            _ => self.value(n),
        }
    }
    /// The scalars of a value in order, each with its offset in memory, and
    /// the size of the whole. Everything is aligned to its own size.
    pub fn layout(&self, t: Ty) -> (Vec<(Ty, u64)>, u64) {
        let (mut parts, size) = self.parts(t);
        for (ty, _) in &mut parts {
            *ty = register(*ty);
        }
        (parts, size)
    }
    fn parts(&self, t: Ty) -> (Vec<(Ty, u64)>, u64) {
        let (mut parts, mut end, mut align) = (Vec::new(), 0u64, 1);
        let mut add = |t: Ty| {
            let (inner, size) = self.parts(t);
            let wide = inner
                .iter()
                .map(|p| crate::ir::size(register(p.0)))
                .max()
                .unwrap();
            let at = end.next_multiple_of(wide);
            parts.extend(inner.into_iter().map(|(t, k)| (t, at + k)));
            (end, align) = (at + size, wide.max(align));
        };
        match self.shape(t) {
            Some(Shape::Struct(fields)) => fields.iter().for_each(|f| add(f.1)),
            Some(Shape::Result(inner)) => [Ty::Bool, *inner, U64].into_iter().for_each(add),
            Some(Shape::Enum(_)) => return (vec![(Ty::U(8), 0)], 1),
            None => return (vec![(t, 0)], crate::ir::size(register(t))),
        }
        (parts, end.next_multiple_of(align))
    }
    /// Whether any bytes are a value of the type.
    pub fn open(&self, t: Ty) -> bool {
        match self.shape(t) {
            None => t.numeric(),
            Some(Shape::Struct(fields)) => fields.iter().all(|f| self.open(f.1)),
            Some(_) => false,
        }
    }
    /// Whether equality and searching make sense.
    pub fn compares(&self, t: Ty) -> bool {
        t.object().is_none() && matches!(self.shape(t), None | Some(Shape::Enum(_)))
    }
    pub fn name(&self, t: Ty) -> String {
        if let Some(inner) = t.object() {
            let mode = if matches!(t, Ty::Box(_)) {
                "box"
            } else {
                "shared"
            };
            format!("({mode} {})", self.name(inner))
        } else if let Ty::Named(k) = t {
            self.items[k as usize].0.clone()
        } else {
            t.to_string()
        }
    }
    /// The position of a variant, if the type is an enum that has it.
    pub fn tag(&self, t: Ty, name: &str) -> Option<usize> {
        match self.shape(t)? {
            Shape::Enum(tags) => tags.iter().position(|s| s == name),
            _ => None,
        }
    }
    /// The name in the source.
    pub fn word(&self, t: Ty) -> &str {
        match t {
            Ty::Named(k) => &self.items[k as usize].0,
            _ => t.word().unwrap_or("void"),
        }
    }
    pub fn imported(&self, t: Ty) -> bool {
        matches!(t, Ty::Named(k) if (k as usize) < self.foreign)
    }
    pub fn shape(&self, t: Ty) -> Option<&Shape> {
        if let Ty::Named(k) = t {
            Some(&self.items[k as usize].1)
        } else {
            None
        }
    }
}
