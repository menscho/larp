//! One arena, with a free list for each block size. The first word of a
//! returned block becomes the link. Only a shared object needs a live header.
use super::*;

/// Non-escaping sites get fixed offsets at the start of the arena.
#[derive(Default)]
pub struct Heap {
    pub bytes: u64,
    pub fixed: u64,
    pub sites: HashMap<(usize, u32), u64>,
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

    pub(super) fn release(&mut self, ty: Ty, base: Src) {
        let done = self.label();
        if matches!(ty, Ty::Shared(_)) {
            let n = self.load(U64, base, Src::K(0));
            let left = self.bin(Bin::Sub, U64, n, Src::K(1));
            self.store(U64, base, Src::K(0), left);
            self.branch(Bin::Ne, U64, left, Src::K(0), true, done);
        }
        let (words, slot, _) = self.heap_words(ty);
        let next = self.load(U64, words, slot);
        self.store(U64, base, Src::K(0), next);
        self.store(U64, words, slot, base);
        self.mark(done);
    }

    /// Early exits emit cleanup without changing the stack on other paths.
    pub(super) fn cleanup(&mut self, start: usize, moved: Option<usize>) {
        for i in (start..self.held.len()).rev() {
            if Some(i) != moved {
                let (ty, base) = self.held[i];
                self.release(ty, base);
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
        let i = self.held[start..].iter().rposition(|&p| p == (ty, base))?;
        Some((Val::new(ty, base), start + i))
    }

    pub(super) fn handle(&self, n: &Node) -> Option<(Ty, Src, bool)> {
        match self.lookup(n.atom().ok()?)? {
            Local::Val(v, writable) if v.ty.object().is_some() => Some((v.ty, v.one, *writable)),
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
                self.held.push((ty, Src::R(d)));
                return Ok((ty, Src::R(d)));
            }
            return Ok((ty, base));
        }
        let v = self.expr(n, want)?;
        let v = self.pin(v, later);
        self.held.push((v.ty, v.one));
        Ok((v.ty, v.one))
    }
}
