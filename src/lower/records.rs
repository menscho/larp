use super::*;
use crate::records::Shape;
impl<'a> Lower<'a> {
    /// The position and type of a field.
    pub(super) fn field(&self, of: Ty, key: &Node) -> Result<(usize, Ty)> {
        let Some(Shape::Struct(fields)) = self.records.shape(of) else {
            return Err(key.span.err("E_TYPE", "only a struct has fields"));
        };
        let id = key.name()?;
        let found = fields.iter().position(|f| f.0 == id).ok_or_else(|| {
            let known: Vec<_> = fields.iter().map(|f| f.0.as_str()).collect();
            let known = known.join(", ");
            key.span
                .err("E_NAME", format!("unknown field '{id}', expected {known}"))
        })?;
        Ok((found, fields[found].1))
    }
    pub(super) fn record(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Value> {
        let bad = || span.err("E_TYPE", format!("wrong type or arguments for '{op}'"));
        let types = self.records;
        match (op, args) {
            ("new", [name, values @ ..]) => {
                let t = types.at(name)?;
                let Some(Shape::Struct(fields)) = types.shape(t) else {
                    return Err(bad());
                };
                if values.len() != fields.len() {
                    let known: Vec<_> = fields.iter().map(|f| format!("{} {}", f.0, f.1)).collect();
                    let known = known.join(", ");
                    let text = format!("expected {} values, one per field: {known}", fields.len());
                    return Err(span.err("E_ARITY", text));
                }
                let mut init = Vec::new();
                for (v, (_, ty)) in values.iter().zip(fields) {
                    init.push(self.typed(v, *ty)?.code);
                }
                Ok(self.eval(t, format_args!("({}){{{}}}", t.c(), init.join(","))))
            }
            ("field", [object, key]) => {
                let v = self.scalar(object, None)?;
                let (i, t) = self.field(v.ty, key)?;
                Ok(self.eval(t, format_args!("{}.m{i}", v.code)))
            }
            ("variant", [name, key]) => {
                let t = types.at(name)?;
                let Some(Shape::Enum(tags)) = types.shape(t) else {
                    return Err(bad());
                };
                let id = key.name()?;
                let index = tags.iter().position(|s| s == id).ok_or_else(|| {
                    let known = tags.join(", ");
                    key.span.err(
                        "E_NAME",
                        format!("unknown variant '{id}', expected {known}"),
                    )
                })?;
                Ok(Value::new(t, self.code(index)))
            }
            ("ok" | "err", [name, x]) => {
                let t = types.at(name)?;
                let Some(Shape::Result(inner)) = types.shape(t) else {
                    return Err(bad());
                };
                if op == "ok" {
                    let v = self.typed(x, *inner)?;
                    Ok(self.eval(t, format_args!("({}){{1,{},0}}", t.c(), v.code)))
                } else {
                    let e = self.typed(x, U64)?;
                    Ok(self.eval(t, format_args!("({}){{.error={}}}", t.c(), e.code)))
                }
            }
            ("is_ok" | "unwrap" | "error", [r]) => {
                let v = self.scalar(r, None)?;
                let Some(Shape::Result(inner)) = types.shape(v.ty) else {
                    return Err(bad());
                };
                let id = v.code;
                if op == "is_ok" {
                    return Ok(self.eval(Ty::Bool, format_args!("{id}.ok")));
                }
                let success = op == "unwrap";
                self.guard(
                    format_args!("{}{}.ok", if success { "" } else { "!" }, id),
                    "R_RESULT",
                    span,
                );
                Ok(self.eval(
                    if success { *inner } else { U64 },
                    format_args!("{id}.{}", if success { "value" } else { "error" }),
                ))
            }
            _ => Err(bad()),
        }
    }
}
