//! One arena, with a free list for each block size. The first word of a
//! returned block becomes the link. Only a shared object needs a live header.
use super::*;

/// Non-escaping sites get fixed offsets at the start of the arena.
#[derive(Default)]
pub struct Heap {
    pub bytes: u64,
    pub fixed: u64,
    pub sites: HashMap<(usize, u32), u64>,
    drops: HashMap<Ty, u32>,
    pending: Vec<(Ty, u32)>,
}

/// If the address is never observed, the fields can live in registers.
/// Bound the search so a long sequence of declarations stays cheap.
pub(super) fn fields_only(nodes: &[Node], name: &str, left: &mut usize) -> bool {
    nodes.iter().all(|n| {
        if *left == 0 {
            return false;
        }
        *left -= 1;
        match &n.form {
            Form::List(v) if matches!(&**v, [op, x, key] if op.is("field") && x.is(name) && matches!(key.form, Form::Atom(_))) => true,
            Form::List(v) => fields_only(v, name, left),
            _ => !n.is(name),
        }
    })
}

impl<'a> Builder<'a> {
    fn heap_base(&mut self) -> Src {
        let d = self.reg(U64);
        self.ops.push(Op::Addr {
            d,
            at: WORD,
            data: false,
        });
        Src::R(d)
    }

    fn heap_words(&mut self, ty: Ty) -> (Src, Src, u64) {
        let bytes = self.records.block(ty);
        let slot = self
            .sizes
            .iter()
            .position(|&n| n == bytes)
            .unwrap_or_else(|| {
                self.sizes.push(bytes);
                self.sizes.len() - 1
            });
        (self.heap_base(), Src::K(2 + slot as u64), bytes)
    }

    pub(super) fn allocate(&mut self, op: &str, x: &'a Node<'a>, at: Span) -> R<Val> {
        let v = self.expr(x, None)?;
        let Ok(ty) = self.records.handle(op, v.ty, at) else {
            return self.no(op, x);
        };
        let base = if let Some(&offset) = self.heap.sites.get(&(self.index, at.start)) {
            let words = self.heap_base();
            let arena = self.load(U64, words, Src::K(0));
            self.bin(Bin::Add, U64, arena, Src::K(offset))
        } else {
            self.acquire(ty, at)
        };
        if matches!(ty, Ty::Shared(_)) {
            self.store(U64, base, Src::K(0), Src::K(1));
        }
        self.keep(base, ty.header(), &v);
        Ok(Val::new(ty, base))
    }

    fn acquire(&mut self, ty: Ty, at: Span) -> Src {
        let (words, slot, bytes) = self.heap_words(ty);
        let (bump, ready) = (self.label(), self.label());
        let p = self.reg(U64);
        let free = self.load(U64, words, slot);
        self.branch(Bin::Eq, U64, free, Src::K(0), true, bump);
        let next = self.load(U64, free, Src::K(0));
        self.store(U64, words, slot, next);
        self.set(p, free);
        self.jump(ready);
        self.mark(bump);
        let used = self.load(U64, words, Src::K(1));
        let end = self.bin(Bin::Add, U64, used, Src::K(bytes));
        let capacity = self.heap.bytes - self.heap.fixed;
        self.guard(Bin::Le, U64, end, Src::K(capacity), "R_MEMORY", at.start);
        self.store(U64, words, Src::K(1), end);
        let arena = self.load(U64, words, Src::K(0));
        let arena = self.bin(Bin::Add, U64, arena, Src::K(self.heap.fixed));
        let first = self.bin(Bin::Add, U64, arena, used);
        self.set(p, first);
        self.mark(ready);
        Src::R(p)
    }

    pub(super) fn retain(&mut self, base: Src) {
        let n = self.load(U64, base, Src::K(0));
        let n = self.bin(Bin::Add, U64, n, Src::K(1));
        self.store(U64, base, Src::K(0), n);
    }

    /// One cleanup function per parent type keeps a diamond of shared fields
    /// from duplicating the code for all descendants at every release.
    pub(super) fn release(&mut self, ty: Ty, base: Src) {
        if self.records.links(ty.object().unwrap()).is_empty() {
            return self.recycle(ty, base);
        }
        let f = match self.heap.drops.get(&ty) {
            Some(&f) => f,
            None => {
                let f = self.outlined(Func::default());
                self.heap.drops.insert(ty, f);
                self.heap.pending.push((ty, f));
                f
            }
        };
        self.ops.push(Op::Call {
            f,
            args: [base].into(),
            d: [].into(),
        });
    }

    pub(super) fn destructors(&mut self) {
        while let Some((ty, f)) = self.heap.pending.pop() {
            let p = self.reg(U64);
            self.recycle(ty, Src::R(p));
            self.ops.push(Op::Ret { v: [].into() });
            let body = Func {
                params: vec![p],
                ops: self.finish(),
                ..Func::default()
            };
            self.outlined[f as usize - self.functions.len()] = body;
        }
    }

    fn recycle(&mut self, ty: Ty, base: Src) {
        let done = self.label();
        if matches!(ty, Ty::Shared(_)) {
            let n = self.load(U64, base, Src::K(0));
            let left = self.bin(Bin::Sub, U64, n, Src::K(1));
            self.store(U64, base, Src::K(0), left);
            self.branch(Bin::Ne, U64, left, Src::K(0), true, done);
        }
        self.count_at(ty.object().unwrap(), base, ty.header(), false);
        let (words, slot, _) = self.heap_words(ty);
        let next = self.load(U64, words, slot);
        self.store(U64, base, Src::K(0), next);
        self.store(U64, words, slot, base);
        self.mark(done);
    }

    /// The value in registers owns each embedded handle separately.
    pub(super) fn keep_alive(&mut self, v: &Val) {
        if v.ty.object().is_some() {
            self.held.push(Held::Object(v.ty, v.one));
        }
        for link in self.records.links(v.ty) {
            self.held.push(Held::Object(link.ty, v.part(link.part)));
        }
    }

    pub(super) fn retain_value(&mut self, v: &Val) {
        if matches!(v.ty, Ty::Shared(_)) {
            self.retain(v.one);
        }
        for link in self.records.links(v.ty) {
            self.retain(v.part(link.part));
        }
    }

    pub(super) fn release_value(&mut self, v: &Val) {
        if v.ty.object().is_some() {
            self.release(v.ty, v.one);
        }
        for link in self.records.links(v.ty) {
            self.release(link.ty, v.part(link.part));
        }
    }

    pub(super) fn replace(&mut self, b: View, k: Src, v: &Val) {
        if self.records.managed(b.ty) {
            let at = self.element(b.ty, b.base, k);
            self.count_at(b.ty, at, 0, false);
            self.keep(at, 0, v);
        } else {
            self.give(b.ty, b.base, k, v);
        }
    }

    /// Skip ordinary fields, even in a wide nested record.
    fn count_at(&mut self, ty: Ty, base: Src, from: u64, retain: bool) {
        let records = self.records;
        let mut visit = |ty, at| {
            let child = self.load(U64, base, Src::K((from + at) / 8));
            if retain {
                self.retain(child);
            } else {
                self.release(ty, child);
            }
        };
        if matches!(ty, Ty::Shared(_)) {
            visit(ty, 0);
        }
        for link in records.links(ty) {
            visit(link.ty, link.at);
        }
    }

    /// Only the live prefix owns its entries. A pop transfers its last one.
    pub(super) fn drop_items(&mut self, l: List) {
        let len = self.load(U64, l.head, Src::K(0));
        self.count_items(l.ty, l.base, len, false);
    }

    pub(super) fn count_items(&mut self, ty: Ty, base: Src, len: Src, retain: bool) {
        let e = self.indexed(Src::K(0), len);
        let Local::Val(i, _) = &e.local else {
            unreachable!()
        };
        let at = self.element(ty, base, i.one);
        self.count_at(ty, at, 0, retain);
        self.close(e);
    }

    /// Early exits emit cleanup without changing the stack on other paths.
    pub(super) fn cleanup(&mut self, start: usize, moved: Option<usize>) {
        for i in (start..self.held.len()).rev() {
            if Some(i) != moved {
                match self.held[i] {
                    Held::Object(ty, base) => self.release(ty, base),
                    Held::List(l) => self.drop_items(l),
                }
            }
        }
    }

    pub(super) fn close_scope(&mut self, start: usize, moved: Option<usize>) {
        self.cleanup(start, moved);
        self.held.truncate(start);
    }

    /// Transfer one owner out of a closing scope. Two retained references
    /// may use the same register, so skip exactly one release.
    pub(super) fn transfer(&self, n: &Node, start: usize) -> Option<(Val, usize)> {
        if self.held.len() == start {
            return None;
        }
        let (ty, base, _) = self.handle(n)?;
        let i = self.held[start..]
            .iter()
            .rposition(|&p| matches!(p, Held::Object(t, b) if (t, b) == (ty, base)))?;
        Some((Val::new(ty, base), start + i))
    }

    pub(super) fn handle(&self, n: &Node) -> Option<(Ty, Src, bool)> {
        match self.lookup(n.atom().ok()?)? {
            Local::Val(v, writable) if v.ty.object().is_some() => Some((v.ty, v.one, *writable)),
            _ => None,
        }
    }

    pub(super) fn fixed_owner(&self, n: &Node) -> Option<&Val> {
        match self.lookup(n.atom().ok()?)? {
            Local::Val(v, false) if self.records.managed(v.ty) => Some(v),
            _ => None,
        }
    }

    /// Borrows of fixed bindings need no count change. Preserve a variable
    /// across operands that might replace its last owning reference.
    pub(super) fn borrow(
        &mut self,
        n: &'a Node<'a>,
        later: &[Node],
        want: Option<Ty>,
    ) -> R<(Ty, Src)> {
        if let Some((ty, base, writable)) = self.handle(n) {
            if writable && matches!(ty, Ty::Shared(_)) && rebinds(later, n.atom().unwrap()) {
                let d = self.reg(U64);
                self.set(d, base);
                self.retain(Src::R(d));
                self.held.push(Held::Object(ty, Src::R(d)));
                return Ok((ty, Src::R(d)));
            }
            return Ok((ty, base));
        }
        let v = self.expr(n, want)?;
        let v = self.pin(v, later);
        self.held.push(Held::Object(v.ty, v.one));
        Ok((v.ty, v.one))
    }
}
