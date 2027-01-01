//! Parallel calls. Where the system has threads, each part gets one with its
//! own storage. Elsewhere the program runs the parts in order. Both give the
//! same result, since no part sees what another one writes.
use super::*;

/// The most parts of one call. `grow.c` has room for as many threads.
pub const PARTS: u64 = 64;

impl<'a> Builder<'a> {
    /// A function that gets the address of a job and the number of a part.
    fn part(&mut self, body: impl FnOnce(&mut Self, Src, Src)) -> u32 {
        let ops = std::mem::take(&mut self.ops);
        let labels = std::mem::take(&mut self.labels);
        let params = [self.reg(U64), self.reg(U64)];
        body(self, Src::R(params[0]), Src::R(params[1]));
        self.ops.push(Op::Ret { v: [].into() });
        let f = Func {
            ops: self.finish(),
            params: params.into(),
            ..Func::default()
        };
        (self.ops, self.labels) = (ops, labels);
        self.outlined(f)
    }
    /// A job begins with the elements per part, and how many parts have one
    /// more.
    fn split(&mut self, job: Src, len: Src, n: Src) {
        for (i, op) in [(0, Bin::Div), (1, Bin::Rem)] {
            let v = self.bin(op, U64, len, n);
            self.store(U64, job, Src::K(i), v);
        }
    }
    /// The elements of a part, as the first one and how many.
    fn share(&mut self, job: Src, k: Src) -> (Src, Src) {
        let [each, more] = [0, 1].map(|i| self.load(U64, job, Src::K(i)));
        let next = self.bin(Bin::Add, U64, k, Src::K(1));
        let [start, end] = [k, next].map(|k| {
            let skip = self.bin(Bin::Mul, U64, k, each);
            let longer = self.bin(Bin::Min, U64, k, more);
            self.bin(Bin::Add, U64, skip, longer)
        });
        (start, self.bin(Bin::Sub, U64, end, start))
    }
    fn parts(&mut self, f: u32, job: Src, n: Src) {
        let (top, end) = (self.label(), self.label());
        let [done] = self.host(Host::Parts(f), &[job, n], [Ty::Bool]);
        self.branch(Bin::Ne, Ty::Bool, done, Src::K(0), true, end);
        let i = self.reg(U64);
        self.set(i, Src::K(0));
        self.mark(top);
        self.ops.push(Op::Call {
            f,
            args: [job, Src::R(i)].into(),
            d: [].into(),
        });
        self.add(i, Src::K(1));
        self.branch(Bin::Lt, U64, Src::R(i), n, true, top);
        self.mark(end);
    }

    /// (parallel COUNT FN VIEW ARG ...)
    pub(super) fn parallel(
        &mut self,
        count: &'a Node<'a>,
        name: &'a Node<'a>,
        args: &'a [Node<'a>],
    ) -> R<Val> {
        let Some(&j) = name.atom().ok().and_then(|f| self.symbols.get(f)) else {
            return self.no("parallel", name);
        };
        let at = name.span.start;
        let j = self.picks.get(&(self.index, at)).copied().unwrap_or(j);
        let n = self.typed(count, U64)?;
        let n = self.pin(n, args).one;
        let last = self.bin(Bin::Sub, U64, n, Src::K(1));
        let most = Src::K(PARTS);
        self.guard(Bin::Lt, U64, last, most, "R_BOUNDS", count.span.start);
        let given = self.given(j, args)?;
        let types: Vec<_> = (self.signature(j).iter().zip(&given))
            .map(|(r, _)| self.m.regs[*r as usize])
            .collect();
        let job = self.storage(8 * (2 + given.len()) as u64, false, name)?;
        self.split(job, given[1], n);
        for (i, (ty, v)) in types.iter().zip(&given).enumerate() {
            let to = self.element(U64, job, Src::K(i as u64 + 2));
            self.store(*ty, to, Src::K(0), *v);
        }
        let of = self.functions[j].params[0].ty;
        let f = self.part(|b, job, k| {
            let (start, len) = b.share(job, k);
            let mut args = Vec::new();
            for (i, ty) in types.iter().enumerate() {
                let from = b.element(U64, job, Src::K(i as u64 + 2));
                args.push(b.load(*ty, from, Src::K(0)));
            }
            args[0] = b.element(of, args[0], start);
            args[1] = len;
            args.push(start);
            b.enter(j, args, Vec::new());
        });
        self.parts(f, job, n);
        Ok(Val::unit())
    }

    /// (parallel_sum FN LO HI [COUNT])
    pub(super) fn parallel_sum(
        &mut self,
        name: &'a Node<'a>,
        lo: &'a Node<'a>,
        hi: &'a Node<'a>,
        count: u64,
    ) -> R<Val> {
        let Some(&j) = name.atom().ok().and_then(|f| self.symbols.get(f)) else {
            return self.no("parallel_sum", name);
        };
        let lo = self.typed(lo, U64)?;
        let lo = self.pin(lo, std::slice::from_ref(hi)).one;
        let hi = self.word(hi)?;
        let end = self.bin(Bin::Max, U64, lo, hi);
        let len = self.bin(Bin::Sub, U64, end, lo);
        // After the first value each part has a place for its sum.
        let job = self.storage(8 * (3 + count), false, name)?;
        self.split(job, len, Src::K(count));
        self.store(U64, job, Src::K(2), lo);
        let f = self.part(|b, job, k| {
            let (start, len) = b.share(job, k);
            let [i, total, v] = [U64; 3].map(|t| b.reg(t));
            let lo = b.load(U64, job, Src::K(2));
            let start = b.bin(Bin::Add, U64, lo, start);
            let stop = b.bin(Bin::Add, U64, start, len);
            b.set(i, start);
            b.set(total, Src::K(0));
            let (top, end) = (b.label(), b.label());
            b.branch(Bin::Ne, U64, start, stop, false, end);
            b.mark(top);
            b.enter(j, vec![Src::R(i)], vec![v]);
            b.add(total, Src::R(v));
            b.add(i, Src::K(1));
            b.branch(Bin::Ne, U64, Src::R(i), stop, true, top);
            b.mark(end);
            let to = b.bin(Bin::Add, U64, k, Src::K(3));
            b.store(U64, job, to, Src::R(total));
        });
        self.parts(f, job, Src::K(count));
        let mut total = Src::K(0);
        for k in 0..count {
            let v = self.load(U64, job, Src::K(3 + k));
            total = self.bin(Bin::Add, U64, total, v);
        }
        Ok(Val::new(U64, total))
    }
    /// Call a function from outside of its group.
    fn enter(&mut self, j: usize, mut args: Vec<Src>, d: Vec<Reg>) {
        self.signature(j);
        if self.groups[j] != 0 {
            args.push(Src::K(0));
        }
        self.ops.push(Op::Call {
            f: j as u32,
            args: args.into(),
            d: d.into(),
        });
    }
}
