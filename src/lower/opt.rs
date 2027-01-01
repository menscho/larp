//! Small, local proofs. Any other syntax goes through the normal lowering path.
use super::*;

// A named buffer cannot escape through a slice, transform or call. Restrict
// stores to unsigned constants, preserving the original type at each load.
pub(super) fn physical(nodes: &[Node], name: &str, ty: Ty, fuel: &mut usize) -> Ty {
    fn scan(n: &Node, id: &str, max: &mut u64, wrote: &mut bool, fuel: &mut usize) -> bool {
        if *fuel == 0 {
            return false;
        }
        *fuel -= 1;
        if n.is(id) {
            return false;
        }
        let Form::List(items) = &n.form else {
            return true;
        };
        // An element update can store any value.
        if let Ok((op, [place, _])) = n.call()
            && (op == "set" || update(op).is_some())
            && matches!(place.call(), Ok(("get", [a, _])) if a.is(id))
        {
            return false;
        }
        if let Ok((op, [a, tail @ ..])) = n.call()
            && a.is(id)
        {
            match (op, tail) {
                ("get", [_]) | ("len" | "sum", []) => (),
                ("put", [_, v]) => {
                    let Some(k) = v
                        .atom()
                        .ok()
                        .and_then(int_literal)
                        .and_then(|i| u64::try_from(i).ok())
                    else {
                        return false;
                    };
                    *max = (*max).max(k);
                    *wrote = true;
                }
                _ => return false,
            }
            return tail.iter().all(|n| scan(n, id, max, wrote, fuel));
        }
        items.iter().all(|n| scan(n, id, max, wrote, fuel))
    }
    if !matches!(ty, Ty::U(16 | 32 | 64)) {
        return ty;
    }
    let mut max = 0;
    let mut wrote = false;
    if nodes
        .iter()
        .all(|n| scan(n, name, &mut max, &mut wrote, fuel))
        && wrote
    {
        for bits in [8, 16, 32] {
            if bits < ty.bits() && max < (1u64 << bits) {
                return Ty::U(bits);
            }
        }
    }
    ty
}

// An unconditional full-range store of a literal cannot observe the previous contents.
pub(super) fn overwritten(next: Option<&Node>, name: &str, n: u64) -> bool {
    let Some(Ok(("for", [id, lo, hi, body]))) = next.map(Node::call) else {
        return false;
    };
    lo.is("0")
        && (hi.atom().ok().and_then(int_literal) == Some(n as i128)
            || matches!(hi.call(),Ok(("len",[b])) if b.is(name)))
        && matches!(body.call(),Ok(("put",[b,i,v])) if b.is(name) && id.atom().is_ok_and(|s|i.is(s))
            && (v.is("true") || v.is("false") || v.atom().ok().and_then(int_literal).is_some()))
}

// Only infallible element-local arithmetic can be reordered across indices.
fn pointwise(n: &Node, id: &str) -> bool {
    match &n.form {
        Form::Atom(s) => *s == id || int_literal(s).is_some() || matches!(*s, "true" | "false"),
        _ => {
            matches!(n.call(),Ok(("+"|"-"|"*"|"&"|"|"|"^"|"min"|"max"|"neg"|"bitnot"|"not"|"=="|"!="|"<"|">"|"<="|">="|"if",args))
            if args.iter().all(|x|pointwise(x,id)))
        }
    }
}

impl<'a> Lower<'a> {
    pub(super) fn fuse(&mut self, a: &'a Node<'a>, b: &'a Node<'a>) -> Result<bool> {
        if self.symbols.contains_key("map") {
            return Ok(false);
        }
        let (Ok(("map", [x, src, f])), Ok(("map", [y, dst, g]))) = (a.call(), b.call()) else {
            return Ok(false);
        };
        let Ok(name) = src.name() else {
            return Ok(false);
        };
        if !self.plain() || !dst.is(name) || !pointwise(f, x.name()?) || !pointwise(g, y.name()?) {
            return Ok(false);
        }
        let buf = self.buffer(src, true)?;
        let (i, _) = self.each(x, &buf)?;
        let first = self.typed(f, buf.ty)?;
        self.scopes.pop();
        self.scopes.push(HashMap::default());
        self.bind(y, Local::Scalar(first, false))?;
        let second = self.typed(g, buf.ty)?;
        self.scopes.pop();
        if let Some(bit) = buf.bit {
            self.line(format_args!(
                "l_bit_put({},{bit}+{i},{});",
                buf.name, second.code
            ));
        } else {
            self.line(format_args!("{}[{i}] = {};", buf.name, second.code));
        }
        self.line("}");
        self.body.fused += 1;
        Ok(true)
    }
}

impl<'a> Lower<'a> {
    // Replace a private, single-use staging copy followed by a write of exactly
    // that prefix. No arbitrary index expressions can observe the omitted binding.
    pub(super) fn write_through(
        &mut self,
        decl: &'a Node<'a>,
        output: &'a Node<'a>,
        index: usize,
        plan: &Lifetimes,
    ) -> Result<bool> {
        let Ok(("buf", [id, ty, size])) = decl.call() else {
            return Ok(false);
        };
        let Ok(("write", [dst, amount])) = output.call() else {
            return Ok(false);
        };
        let Ok(("copy", [src, temp])) = amount.call() else {
            return Ok(false);
        };
        let Ok(name) = id.name() else {
            return Ok(false);
        };
        if !ty.is("u8")
            || !dst.is(name)
            || !temp.is(name)
            || src.is(name)
            || self.symbols.contains_key("copy")
            || matches!(src.form, Form::List(_))
            || self.lookup(name).is_some()
            || !plan.last_at(name, index + 1)
        {
            return Ok(false);
        }
        let Some(n) = size
            .atom()
            .ok()
            .and_then(int_literal)
            .filter(|n| (1..=0x7fff_ffff).contains(n))
        else {
            return Ok(false);
        };
        self.body.buffers += n as u64;
        if self.body.buffers > 0x7fff_ffff {
            return Err(size.span.err("E_LENGTH", "declared buffers exceed 2 GiB"));
        }
        let b = self.bytes(src, false)?;
        if b.known.is_none_or(|len| len > n as u64) {
            self.line(format_args!(
                "if ({} > {n}ULL) L_TRAP(\"R_BOUNDS\");",
                b.len
            ));
        }
        self.body.copies_removed += 1;
        self.body.effects |= OUTPUT;
        self.body.repeat_output |= self.loops != 0;
        self.line(format_args!("l_write(1,{},{});", b.name, b.len));
        Ok(true)
    }
}
