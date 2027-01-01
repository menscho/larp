//! AArch64. x7, x8, x16, x17 and d0-d2 are scratch. x18 is platform
//! reserved. Runtime functions accept and return raw bits in integer registers.
use super::native::*;
use super::*;
use crate::link::{Object, Reloc};

const ARGS: [u8; 7] = [0, 1, 2, 3, 4, 5, 6];
static MACHINE: Machine = Machine {
    ints: &[9, 10, 11, 12, 13, 14, 15, 0, 1, 2, 3, 4, 5, 6],
    floats: &[3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    args: ARGS,
    rets: ARGS,
    changes: 0x00ff_ffff,
    x64: false,
};
#[derive(Default)]
struct Arm {
    code: Vec<u8>,
    relocs: Vec<Reloc>,
}
type Gen<'a> = Generator<'a, Arm>;
fn fp(ty: Ty) -> u32 {
    if ty == Ty::F(64) { 1 << 22 } else { 0 }
}
fn signed(ty: Ty) -> bool {
    matches!(ty, Ty::I(_))
}
fn r(x: u8) -> u32 {
    u32::from(x)
}
impl Arm {
    fn emit(&mut self, ins: u32) {
        self.code.extend(ins.to_le_bytes());
    }
    fn op(&mut self, ins: u32, d: u8, a: u8, b: u8) {
        self.emit(ins | r(d) | r(a) << 5 | r(b) << 16);
    }
    fn imm(&mut self, d: u8, v: u64) {
        for i in 0..4 {
            let part = (v >> (16 * i)) as u16;
            if i == 0 || part != 0 {
                let op = if i == 0 { 0xd2800000 } else { 0xf2800000 };
                self.emit(op | i << 21 | u32::from(part) << 5 | r(d));
            }
        }
    }
    fn add(&mut self, d: u8, n: u32, sub: bool) {
        let op = if sub { 0xd1000000 } else { 0x91000000 };
        for k in [n & 4095, (n >> 12) | 4096] {
            if k & 4095 != 0 {
                self.emit(op | k << 10 | (r(d) * 33));
            }
        }
    }
    fn reloc(&mut self, kind: u16, symbol: u32, ins: u32) {
        self.relocs.push(Reloc {
            at: self.code.len() as u32,
            symbol,
            kind,
        });
        self.emit(ins);
    }
    fn addr(&mut self, d: u8, symbol: u32, n: u32) {
        self.reloc(4, symbol, 0x90000000 | r(d));
        self.reloc(6, symbol, 0x91000000 | (r(d) * 33));
        if n >= 1 << 24 {
            self.imm(7, n.into());
            self.op(0x8b000000, d, d, 7);
        } else {
            self.add(d, n, false);
        }
    }
    fn jump(&mut self, call: bool) -> usize {
        let at = self.code.len();
        self.emit(if call { 0x94000000 } else { 0x14000000 });
        at
    }
    fn point(&mut self, at: usize, to: usize) {
        let delta = (to as u32).wrapping_sub(at as u32);
        let ins = (delta >> 2 & 0x3ffffff) | ((self.code[at + 3] as u32) << 24);
        self.code[at..at + 4].copy_from_slice(&ins.to_le_bytes());
    }
    fn extend(&mut self, ty: Ty, d: u8) {
        if ty.bits() < 64 {
            let op = if signed(ty) { 0x93400000 } else { 0xd3400000 };
            self.emit(op | (r(ty.bits()) - 1) << 10 | (r(d) * 33));
        }
    }
    fn slot(&mut self, load: bool, l: Loc, mem: Loc) {
        let (base, i) = match mem {
            Loc::S(i) if i < 4096 => (31, i),
            Loc::S(i) => {
                self.emit(0x914023e8);
                (8, i - 4096)
            }
            Loc::A(i) => {
                self.addr(8, AREA, 8 * i);
                (8, 0)
            }
            _ => unreachable!(),
        };
        let op = match l {
            Loc::R(d) => 0xf9000000 | r(d),
            Loc::X(d) => 0xfd000000 | r(d),
            _ => unreachable!(),
        };
        self.emit(op | u32::from(load) << 22 | i << 10 | base << 5);
    }
    fn mov(&mut self, d: Loc, s: Loc) {
        use Loc::*;
        if d == s {
            return;
        }
        match (d, s) {
            (Gone, _) | (_, Gone) => {}
            (R(d), K(v)) => self.imm(d, v),
            (X(d), K(v)) => {
                self.imm(7, v);
                self.mov(X(d), R(7));
            }
            (R(d), R(s)) => self.op(0xaa000000, d, 31, s),
            (X(d), X(s)) => self.op(0x1e604000, d, s, 0),
            (R(d), X(s)) => self.op(0x9e660000, d, s, 0),
            (X(d), R(s)) => self.op(0x9e670000, d, s, 0),
            (R(_) | X(_), _) => self.slot(true, d, s),
            (_, R(_) | X(_)) => self.slot(false, s, d),
            (S(_) | A(_), _) => {
                self.mov(R(16), s);
                self.slot(false, R(16), d);
            }
            _ => unreachable!(),
        }
    }
    fn preserve(&mut self, mut mask: u32, mut base: u32, load: bool) {
        while mask != 0 {
            let i = mask.trailing_zeros() as u8;
            self.slot(
                load,
                if i < 16 { Loc::R(i) } else { Loc::X(i - 16) },
                Loc::S(base),
            );
            base += 1;
            mask &= mask - 1;
        }
    }
}
impl Copies for Gen<'_> {
    fn transfer(&mut self, d: Loc, s: Loc) {
        self.a.mov(d, s);
    }
    fn swap(&mut self, d: Loc, s: Loc) {
        self.a.mov(Loc::R(17), s);
        self.a.mov(s, d);
        self.a.mov(d, Loc::R(17));
    }
}
impl Gen<'_> {
    fn service(&mut self, name: &'static str) {
        let symbol = self.symbol(name);
        self.a.reloc(3, symbol, 0x94000000);
    }
    fn int(&mut self, s: Src, tmp: u8) -> u8 {
        match self.src(s) {
            Loc::R(i) => i,
            l => {
                self.a.mov(Loc::R(tmp), l);
                tmp
            }
        }
    }
    fn float(&mut self, s: Src, tmp: u8) -> u8 {
        match self.src(s) {
            Loc::X(i) => i,
            l => {
                self.a.mov(Loc::X(tmp), l);
                tmp
            }
        }
    }
    fn compare(&mut self, op: Bin, ty: Ty, a: Src, b: Src) -> u32 {
        if ty.float() {
            let (x, y) = (self.float(a, 0), self.float(b, 1));
            self.a.op(0x1e202000 | fp(ty), 0, x, y);
        } else {
            let (x, y) = (self.int(a, 16), self.int(b, 17));
            if op == Bin::Adds {
                self.a.op(0xab000000, 31, x, y);
                return 7;
            }
            if op == Bin::Muls {
                // The high half repeats the sign of the low one.
                self.a.op(0x9b407c00, 7, x, y);
                self.a.op(0x9b007c00, 16, x, y);
                self.a.op(0xeb80fc00, 31, 7, 16);
                return 0;
            }
            self.a.op(0xeb000000, 31, x, y);
        }
        // Unordered FCMP sets C and V. LO, LS, GT and GE all reject it.
        match op {
            Bin::Eq => 0,
            Bin::Ne => 1,
            Bin::Subs => 7,
            Bin::Lt => {
                if signed(ty) {
                    11
                } else {
                    3
                }
            }
            Bin::Le => {
                if signed(ty) {
                    13
                } else {
                    9
                }
            }
            Bin::Gt => {
                if signed(ty) || ty.float() {
                    12
                } else {
                    8
                }
            }
            Bin::Ge => {
                if signed(ty) || ty.float() {
                    10
                } else {
                    2
                }
            }
            _ => unreachable!(),
        }
    }
    fn binary(&mut self, op: Bin, ty: Ty, a: Src, b: Src) -> Loc {
        use Bin::*;
        if op.compares() {
            let c = self.compare(op, ty, a, b);
            self.a.emit(0x9a9f07f0 | (c ^ 1) << 12);
        } else if ty.float() {
            let (x, y) = (self.float(a, 0), self.float(b, 1));
            let k = match op {
                Add => 2,
                Sub => 3,
                Mul => 0,
                Div => 1,
                Min => 7,
                Max => 6,
                _ => unreachable!(),
            };
            self.a.op(0x1e200800 | fp(ty) | k << 12, 2, x, y);
            return Loc::X(2);
        } else {
            let (x, y) = (self.int(a, 16), self.int(b, 17));
            let ins = match op {
                Add => 0x8b000000,
                Sub => 0xcb000000,
                Mul => 0x9b007c00,
                Div | Rem => {
                    if signed(ty) {
                        0x9ac00c00
                    } else {
                        0x9ac00800
                    }
                }
                And => 0x8a000000,
                Or => 0xaa000000,
                Xor => 0xca000000,
                Shl => 0x9ac02000,
                Shr => {
                    if signed(ty) {
                        0x9ac02800
                    } else {
                        0x9ac02400
                    }
                }
                Min | Max => {
                    self.a.op(0xeb000000, 31, x, y);
                    let lt = if signed(ty) { 11 } else { 3 };
                    0x9a800000 | (lt ^ u32::from(op == Max)) << 12
                }
                _ => unreachable!(),
            };
            if op == Rem {
                self.a.op(ins, 7, x, y);
                self.a.op(0x9b008000 | r(x) << 10, 16, 7, y);
            } else {
                self.a.op(ins, 16, x, y);
            }
            self.a.extend(ty, 16);
        }
        Loc::R(16)
    }
    fn unary(&mut self, op: Un, ty: Ty, a: Src) -> Loc {
        use Un::*;
        if matches!(op, Bits | Natural) {
            return self.src(a);
        }
        if ty.float() {
            let x = self.float(a, 0);
            let ins = match op {
                Neg => 0x1e214000,
                Abs => 0x1e20c000,
                Sqrt => 0x1e21c000,
                _ => unreachable!(),
            };
            self.a.op(ins | fp(ty), 2, x, 0);
            return Loc::X(2);
        }
        self.a.mov(Loc::R(16), self.src(a));
        match op {
            Neg => self.a.op(0xcb000000, 16, 31, 16),
            Abs => {
                self.a.emit(0xf100021f);
                self.a.emit(0xda90a610);
            }
            Not if ty == Ty::Bool => self.a.emit(0xd2400210),
            Not => self.a.op(0xaa200000, 16, 31, 16),
            Clz | Ctz | Popcnt => {
                let bits = ty.bits();
                self.a.extend(Ty::U(bits), 16);
                if op == Popcnt {
                    self.a.mov(Loc::X(0), Loc::R(16));
                    self.a.emit(0x0e205800); // cnt v0.8b
                    self.a.emit(0x0e31b800); // addv b0,v0.8b
                    self.a.emit(0x0e013c10); // umov w16,v0.b[0]
                } else {
                    if op == Ctz {
                        if bits != 64 {
                            self.a.imm(17, 1 << bits);
                            self.a.op(0xaa000000, 16, 16, 17);
                        }
                        self.a.emit(0xdac00210);
                    }
                    self.a.emit(0xdac01210);
                    if op == Clz {
                        self.a.add(16, 64 - r(bits), true);
                    }
                }
                return Loc::R(16);
            }
            _ => unreachable!(),
        }
        self.a.extend(ty, 16);
        Loc::R(16)
    }
    fn convert(&mut self, from: Ty, to: Ty, a: Src) -> Loc {
        if to == Ty::Bool {
            return self.binary(Bin::Ne, from, a, Src::K(0));
        }
        if from.float() {
            let x = self.float(a, 0);
            if to.float() {
                if from == to {
                    return Loc::X(x);
                }
                self.a.op(
                    if to == Ty::F(64) {
                        0x1e22c000
                    } else {
                        0x1e624000
                    },
                    2,
                    x,
                    0,
                );
                return Loc::X(2);
            }
            self.a.op(
                0x9e380000 | fp(from) | u32::from(!signed(to)) << 16,
                16,
                x,
                0,
            );
        } else if to.float() {
            let x = self.int(a, 16);
            self.a.op(
                0x9e220000 | fp(to) | u32::from(!signed(from)) << 16,
                2,
                x,
                0,
            );
            return Loc::X(2);
        } else {
            self.a.mov(Loc::R(16), self.src(a));
        }
        self.a.extend(to, 16);
        Loc::R(16)
    }
    fn frame(&mut self, leave: bool) {
        if !leave {
            self.a.add(31, self.regs.frame, true);
        }
        for (i, &l) in self.regs.keep.iter().chain([&Loc::R(30)]).enumerate() {
            self.a.slot(leave, l, Loc::S(self.regs.slots + i as u32));
        }
        if leave {
            self.a.add(31, self.regs.frame, false);
            self.a.emit(0xd65f03c0);
        }
    }
    fn function(&mut self, index: usize) -> Option<()> {
        let Plan {
            ops,
            dead,
            params,
            moves,
            rets,
            saves,
            base,
            ..
        } = self.regs.plan(self.m, index)?;
        let mut moves = moves.into_iter().peekable();
        let mut saves = saves.into_iter();
        self.starts[index] = self.a.code.len();
        self.frame(false);
        self.copy(&params);
        let mut spots = Vec::new();
        let mut jumps = Vec::new();
        for (k, op) in ops.iter().enumerate() {
            while moves.peek().is_some_and(|m| m.0 == k) {
                let (_, i, to, copy) = moves.next()?;
                let from = std::mem::replace(&mut self.regs.locs[i], to);
                if copy {
                    self.a.mov(to, from);
                }
            }
            spots.push(self.a.code.len());
            if dead[k] {
                continue;
            }
            let save = if matches!(op, Op::Host { .. } | Op::Call { .. }) {
                saves.next()?
            } else {
                0
            };
            self.a.preserve(save, base, false);
            match *op {
                Op::Set { d, s } => self.a.mov(self.at(d), self.src(s)),
                Op::Bin { op, ty, d, a, b } => {
                    let l = self.binary(op, ty, a, b);
                    self.a.mov(self.at(d), l);
                }
                Op::Un { op, ty, d, a } => {
                    let l = self.unary(op, ty, a);
                    self.a.mov(self.at(d), l);
                }
                Op::Cast { from, to, d, a } => {
                    let l = self.convert(from, to, a);
                    self.a.mov(self.at(d), l);
                }
                Op::Jump { to } => jumps.push((self.a.jump(false), to)),
                Op::Branch {
                    op,
                    ty,
                    a,
                    b,
                    when,
                    to,
                } => {
                    let c = self.compare(op, ty, a, b);
                    // Invert over a long branch, whose reach is 128 MiB.
                    self.a.emit(0x54000040 | (c ^ u32::from(when)));
                    jumps.push((self.a.jump(false), to));
                }
                Op::Guard { op, ty, a, b, trap } => {
                    let c = self.compare(op, ty, a, b);
                    self.a.emit(0x54000040 | c);
                    self.traps.push((trap.into(), self.a.jump(false) as u64));
                }
                Op::Trap { trap } => self.traps.push((trap.into(), self.a.jump(false) as u64)),
                Op::Addr { d, at, data } => {
                    self.a.addr(16, if data { DATA } else { STORAGE }, at);
                    self.a.mov(self.at(d), Loc::R(16));
                }
                Op::Load { ty, base, i, .. } | Op::Store { ty, base, i, .. } => {
                    let (x, y) = (self.int(base, 16), self.int(i, 17));
                    let scale = size(ty).trailing_zeros();
                    self.a.op(0x8b000000 | scale << 10, 16, x, y);
                    let ins = 0x39000000 | scale << 30;
                    if let Op::Load { d, .. } = *op {
                        let load = if signed(ty) && scale < 3 { 2 } else { 1 };
                        self.a.op(ins | load << 22, 17, 16, 0);
                        self.a.mov(self.at(d), Loc::R(17));
                    } else if let Op::Store { v, .. } = *op {
                        let z = self.int(v, 17);
                        self.a.op(ins, z, 16, 0);
                    }
                }
                Op::Call { f, ref args, ref d } => {
                    let callee = &self.m.funcs[f as usize];
                    let types = callee
                        .params
                        .iter()
                        .map(|r| self.m.regs[*r as usize].float());
                    let places = self.regs.places(types, &ARGS);
                    let pairs: Vec<_> = places
                        .into_iter()
                        .zip(args.iter().map(|s| self.src(*s)))
                        .collect();
                    self.copy(&pairs);
                    self.calls.push((self.a.jump(true), f));
                    let places = self
                        .regs
                        .places(callee.returns.iter().map(|t| t.float()), &ARGS);
                    let pairs: Vec<_> = d.iter().map(|d| self.at(*d)).zip(places).collect();
                    self.copy(&pairs);
                }
                Op::Host { h, ref args, ref d } => {
                    let (name, extra) = h.abi(false);
                    let pairs: Vec<_> = args
                        .iter()
                        .map(|s| self.src(*s))
                        .chain(extra.into_iter().map(Loc::K))
                        .enumerate()
                        .map(|(i, l)| (Loc::R(i as u8), l))
                        .collect();
                    self.copy(&pairs);
                    self.service(name);
                    for (i, &d) in d.iter().enumerate() {
                        if i == 0 {
                            self.a.mov(self.at(d), Loc::R(0));
                        } else {
                            let more = self.symbol("host_more");
                            self.a.addr(16, more, (i as u32 - 1) * 8);
                            self.a.emit(0xf9400210);
                            self.a.mov(self.at(d), Loc::R(16));
                        }
                    }
                }
                Op::Ret { ref v } => {
                    let pairs: Vec<_> = rets
                        .iter()
                        .copied()
                        .zip(v.iter().map(|s| self.src(*s)))
                        .collect();
                    self.copy(&pairs);
                    self.frame(true);
                }
                Op::Exit { v } => {
                    self.a.mov(Loc::R(0), self.src(v));
                    self.service("host_exit");
                }
            }
            self.a.preserve(save, base, true);
        }
        spots.push(self.a.code.len());
        for (at, to) in jumps {
            self.a.point(at, spots[to as usize]);
        }
        Some(())
    }
}
pub fn compile(m: &Module, limit: Option<u64>) -> Option<Object<'_>> {
    let mut g = Gen::new(m, false, &MACHINE);
    for i in order(m) {
        g.function(i)?;
    }
    // Emit start last, once the depth of every call is known.
    let start = g.a.code.len() as u32;
    g.a.imm(2, limit.unwrap_or(u64::MAX));
    g.service("host_start");
    let most = g.regs.depth(m, m.entry as usize);
    if most > 700 << 10 {
        g.a.imm(0, (most + (256 << 10)).div_ceil(4096));
        g.service("host_stack");
        g.a.emit(0x9100001f); // mov sp,x0
    }
    if m.arena() != 0 {
        g.a.addr(0, STORAGE, 0);
        g.a.imm(1, m.arena());
        g.service("host_arena");
    }
    g.calls.push((g.a.jump(true), m.entry));
    g.service("host_exit");
    if g.a.code.len() >= 1 << 27 {
        return None;
    }
    for (at, f) in g.calls.drain(..) {
        g.a.point(at, g.starts[f as usize]);
    }
    let mut last = 0;
    let texts = traps(m, std::mem::take(&mut g.traps), |first, at| {
        if let Some(offset) = first {
            last = g.a.code.len();
            g.a.addr(0, TEXTS, offset as u32);
            g.a.emit(0x385ff001); // ldurb w1,[x0,#-1]
            g.service("host_trap");
        }
        g.a.point(at, last);
    })?;
    if g.a.code.len() >= 1 << 27 {
        return None;
    }
    let mut object = object(
        m,
        g.a.code,
        g.a.relocs,
        g.consts,
        texts,
        g.regs.area,
        g.symbols,
    );
    object.symbols.push(crate::link::Symbol {
        name: "start",
        section: Some(0),
        value: start,
        public: true,
    });
    Some(object)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backwards_branch_and_trap() {
        let mut m = Module::default();
        m.traps.push("trap".into());
        m.funcs.push(Func {
            ops: vec![Op::Jump { to: 0 }, Op::Trap { trap: 0 }],
            ..Func::default()
        });
        for linux in [false, true] {
            let image = crate::link::arm(compile(&m, Some(12)).unwrap(), linux).unwrap();
            assert_eq!(image.imports.is_empty(), linux);
        }
        let o = compile(&m, Some(12)).unwrap();
        assert!(
            o.sections[0]
                .data
                .windows(4)
                .any(|w| w == 0x14000000u32.to_le_bytes())
        );
        assert_eq!(&*o.sections[4].data, b"\x05trap\n");
    }
}
