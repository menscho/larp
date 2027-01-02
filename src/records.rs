//! Nominal value types. Scalar fields keep value size bounded and forbid escaping borrows.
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
#[derive(Default)]
pub struct Records {
    pub items: Vec<(String, Shape)>,
    ids: HashMap<String, Ty>,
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
                            return Err(part.span.err("E_TYPE", "expected (field scalar)"));
                        };
                        let field = key.name()?;
                        if !used.insert(field) {
                            return Err(key.span.err("E_DUP", "duplicate field"));
                        }
                        fields.push((field.to_owned(), r.stored(t)?));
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
            if r.layout(t).0.len() > 1024 {
                return Err(id.span.err("E_LIMIT", "maximum 1024 scalars in one value"));
            }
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
        ty.header() + self.layout(ty.object().unwrap()).1.next_multiple_of(8)
    }
    /// A type that a field, a buffer or a list can hold.
    pub fn stored(&self, n: &Node) -> Result<Ty> {
        match self.at(n)? {
            Ty::Unit => Err(n.span.err("E_TYPE", "void cannot be stored")),
            t => Ok(t),
        }
    }
    /// The scalars of a value in order, each with its offset in memory, and
    /// the size of the whole. Everything is aligned to its own size.
    pub fn layout(&self, t: Ty) -> (Vec<(Ty, u64)>, u64) {
        if t.object().is_some() {
            return (vec![(U64, 0)], 8);
        }
        let (mut parts, mut end, mut align) = (Vec::new(), 0u64, 1);
        let mut add = |t: Ty| {
            let (inner, size) = self.layout(t);
            let wide = inner.iter().map(|p| crate::ir::size(p.0)).max().unwrap();
            let at = end.next_multiple_of(wide);
            parts.extend(inner.into_iter().map(|(t, k)| (t, at + k)));
            (end, align) = (at + size, wide.max(align));
        };
        match self.shape(t) {
            Some(Shape::Struct(fields)) => fields.iter().for_each(|f| add(f.1)),
            Some(Shape::Result(inner)) => [Ty::Bool, *inner, U64].into_iter().for_each(add),
            Some(Shape::Enum(_)) => return (vec![(Ty::U(8), 0)], 1),
            None => return (vec![(t, 0)], crate::ir::size(t)),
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
