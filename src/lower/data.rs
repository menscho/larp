//! Single-pass operations. The mapped element is a scalar snapshot.
//! No collections escape, and every slice bound is evaluated once.
use super::*;

impl<'a> Lower<'a> {
    pub(super) fn element(&mut self, b: &Buffer, i: &str) -> Value {
        if let Some(bit) = &b.bit {
            self.eval(Ty::Bool, format_args!("l_bit_get({}, {bit}+{i})", b.name))
        } else {
            self.eval(b.ty, format_args!("{}[{i}]", b.name))
        }
    }

    pub(super) fn each(&mut self, id: &'a Node<'a>, b: &Buffer) -> Result<(String, Value)> {
        let i = self.id();
        self.line(format_args!("for(uint64_t {i}=0; {i}<{}; ++{i}) {{", b.len));
        let v = self.element(b, &i);
        self.scopes.push(HashMap::default());
        self.bind(id, Local::Scalar(v.clone(), false))?;
        Ok((i, v))
    }

    pub(super) fn find_eq(&mut self, b: &Buffer, x: &Value) -> Value {
        let (p, n, key) = (&b.name, &b.len, &x.code);
        if let Some(bit) = &b.bit {
            return self.eval(
                U64,
                format_args!("l_skip_bits({p},{bit},{bit}+{n},!{key})-{bit}"),
            );
        }
        if b.ty.bits() == 8 {
            self.body.byte_finds += 1;
            return self.eval(
                U64,
                format_args!("l_find_u8((const uint8_t *){p},{n},(uint8_t){key})"),
            );
        }
        let i = self.eval(U64, "0");
        self.line(format_args!(
            "while ({0} < {n} && {p}[{0}] != {key}) ++{0};",
            i.code
        ));
        i
    }

    pub(super) fn count_where(&mut self, args: &'a [Node<'a>], span: Span) -> Result<Value> {
        let saved = self.active;
        let mut stream = false;
        let total = self.eval(U64, "0");
        match args {
            [id, source, _] if self.stream(source) => {
                let item = self.open_stream(source)?;
                self.scopes.push(HashMap::default());
                self.bind(id, item)?;
                stream = true;
            }
            [id, source, predicate] => {
                let b = self.buffer(source, false)?;
                let plain = self.records.compares(b.ty);
                // Never hoist an effect, trap or iteration-dependent read.
                if plain
                    && let Ok(("==", [left, key])) = predicate.call()
                    && left.is(id.name()?)
                    && self.lookup(id.name()?).is_none()
                    && let Ok(raw) = key.atom()
                    && !key.is(id.atom()?)
                    && (matches!(raw, "true" | "false")
                        || int_literal(raw).is_some()
                        || matches!(self.lookup(raw), Some(Local::Scalar(_, false))))
                {
                    let needle = self.typed(key, b.ty)?;
                    return Ok(self.count_eq(&b, &needle));
                }
                self.each(id, &b)?;
            }
            [id, start, end, _] => {
                let lo = self.typed(start, U64)?;
                let hi = self.typed(end, U64)?;
                self.open_range(id, lo, &hi)?;
            }
            _ => {
                return Err(span.err(
                    "E_ARITY",
                    "use (count x source predicate) or (count i lo hi predicate)",
                ));
            }
        }
        self.loops += 1;
        let yes = self.typed(args.last().unwrap(), Ty::Bool)?;
        self.loops -= 1;
        self.scopes.pop();
        self.line(format_args!("{} += {};\n}}", total.code, yes.code));
        if stream {
            self.input = Input::Free;
        }
        self.active = saved;
        Ok(total)
    }

    pub(super) fn transform(
        &mut self,
        op: &str,
        id: &'a Node<'a>,
        source: &'a Node<'a>,
        expr: &'a Node<'a>,
    ) -> Result<Value> {
        let b = self.buffer(source, true)?;
        let filter = op == "filter";
        let result = if filter {
            self.eval(U64, "0")
        } else {
            Value::unit()
        };
        let (i, original) = self.each(id, &b)?;
        self.loops += 1;
        let v = self.typed(expr, if filter { Ty::Bool } else { b.ty })?;
        self.loops -= 1;
        self.scopes.pop();
        let (target, value) = if filter {
            self.line(format_args!("if (!{}) continue;", v.code));
            (&result.code, original.code)
        } else {
            (&i, v.code)
        };
        if let Some(bit) = &b.bit {
            self.line(format_args!(
                "l_bit_put({}, {bit}+{target}, {value});",
                b.name
            ));
        } else {
            self.line(format_args!("{}[{target}] = {value};", b.name));
        }
        if filter {
            self.line(format_args!("++{};", result.code));
        }
        self.line("}");
        Ok(result)
    }
}
