//! Nominal value types. Scalar fields keep value size bounded and forbid escaping borrows.
use crate::memory::HashMap;
use crate::{
    syntax::{Node, Result},
    types::*,
};
use std::fmt::Write as _;
pub enum Shape {
    Struct(Vec<(String, Ty)>),
    Enum(Vec<String>),
    Result(Ty),
}
#[derive(Default)]
pub struct Records {
    pub items: Vec<(String, Shape)>,
    ids: HashMap<String, Ty>,
}
impl Records {
    pub fn parse<'a>(nodes: &'a [Node<'a>]) -> Result<(Self, &'a [Node<'a>])> {
        let mut r = Self::default();
        for (i, node) in nodes.iter().enumerate() {
            let Ok((op @ ("struct" | "enum" | "result"), args)) = node.call() else {
                return Ok((r, &nodes[i..]));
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
            r.ids.insert(name.into(), Ty::Named(r.items.len() as u16));
            r.items.push((name.into(), shape));
        }
        Ok((r, &[]))
    }
    pub fn at(&self, n: &Node) -> Result<Ty> {
        if let Some(t) = self.ids.get(n.atom()?) {
            Ok(*t)
        } else {
            Ty::at(n)
        }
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
    /// Whether equality and searching make sense.
    pub fn compares(&self, t: Ty) -> bool {
        matches!(self.shape(t), None | Some(Shape::Enum(_)))
    }
    pub fn name(&self, t: Ty) -> String {
        if let Ty::Named(k) = t {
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
    pub fn shape(&self, t: Ty) -> Option<&Shape> {
        if let Ty::Named(k) = t {
            Some(&self.items[k as usize].1)
        } else {
            None
        }
    }
    pub fn emit(&self, c: &mut String) {
        for (k, (_, shape)) in self.items.iter().enumerate() {
            match shape {
                Shape::Enum(_) => writeln!(c, "typedef uint8_t T{k};").unwrap(),
                Shape::Result(t) => writeln!(
                    c,
                    "typedef struct {{_Bool ok; {} value; uint64_t error;}} T{k};",
                    t.c()
                )
                .unwrap(),
                Shape::Struct(fields) => {
                    c.push_str("typedef struct {");
                    for (i, (_, t)) in fields.iter().enumerate() {
                        write!(c, "{} m{i};", t.c()).unwrap();
                    }
                    writeln!(c, "}} T{k};").unwrap();
                }
            }
        }
    }
}
