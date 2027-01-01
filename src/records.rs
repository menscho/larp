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
                        fields.push((field.to_owned(), Ty::scalar(t)?));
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
                    Shape::Result(Ty::scalar(t)?)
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
    pub fn name(&self, t: Ty) -> String {
        if let Ty::Named(k) = t {
            self.items[k as usize].0.clone()
        } else {
            t.to_string()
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
