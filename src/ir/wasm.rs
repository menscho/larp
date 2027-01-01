//! Append the register program to the prelinked WASI host. All registers
//! (including float bits) travel as i64. Only memory addresses use i32.
use super::*;

const HOST: &[u8] = include_bytes!("host.wasm");

fn uint(src: &mut &[u8]) -> u32 {
    let mut n = 0;
    for shift in (0..35).step_by(7) {
        let b = src[0];
        *src = &src[1..];
        n |= u32::from(b & 127) << shift;
        if b < 128 {
            break;
        }
    }
    n
}

fn blob<'a>(src: &mut &'a [u8]) -> &'a [u8] {
    let n = uint(src) as usize;
    src.split_off(..n).unwrap()
}

trait Emit {
    fn u(&mut self, n: u32);
    fn imm(&mut self, op: u8, n: u64);
    fn ins(&mut self, op: u8, n: u32);
    fn blob(&mut self, data: &[u8]);
}

impl Emit for Vec<u8> {
    fn u(&mut self, mut n: u32) {
        while n >= 128 {
            self.push(n as u8 | 128);
            n >>= 7;
        }
        self.push(n as u8);
    }

    fn imm(&mut self, op: u8, n: u64) {
        self.push(op);
        let mut n = n as i64;
        loop {
            let b = n as u8 & 127;
            n >>= 7;
            if n == -(i64::from(b >> 6)) {
                self.push(b);
                return;
            }
            self.push(b | 128);
        }
    }

    fn ins(&mut self, op: u8, n: u32) {
        self.push(op);
        self.u(n);
    }

    fn blob(&mut self, data: &[u8]) {
        self.u(data.len() as u32);
        self.extend(data);
    }
}

struct Gen {
    b: Vec<u8>,
    hosts: Vec<(&'static [u8], u32, &'static [u8])>,
    more: u32,
    first: u32,
    data: u32,
    storage: u32,
    scratch: u32,
    arena: bool,
    traps: Vec<(u32, u64)>,
    locals: Vec<u32>,
    next: u32,
}

impl Gen {
    fn local(&mut self, r: Reg) -> u32 {
        let i = &mut self.locals[r as usize];
        if *i == u32::MAX {
            *i = self.next;
            self.next += 1;
        }
        *i
    }

    #[inline(never)]
    fn get(&mut self, s: Src) {
        match s {
            Src::K(k) => self.b.imm(0x42, k),
            Src::R(r) => {
                let i = self.local(r);
                self.b.ins(0x20, i);
            }
        }
    }

    #[inline(never)]
    fn set(&mut self, r: Reg) {
        let i = self.local(r);
        self.b.ins(0x21, i);
    }

    #[inline(never)]
    fn extend(&mut self, ty: Ty) {
        match ty {
            Ty::I(8) => self.b.push(0xc2),
            Ty::I(16) => self.b.push(0xc3),
            Ty::I(32) => self.b.push(0xc4),
            Ty::U(n) if n < 64 => {
                self.b.imm(0x42, (1 << n) - 1);
                self.b.push(0x83);
            }
            _ => {}
        }
    }

    #[inline(never)]
    fn value(&mut self, s: Src, ty: Ty) {
        self.get(s);
        match ty {
            Ty::F(32) => self.b.extend([0xa7, 0xbe]),
            Ty::F(_) => self.b.push(0xbf),
            _ => {}
        }
    }

    #[inline(never)]
    fn bits(&mut self, ty: Ty) {
        match ty {
            Ty::F(32) => self.b.extend([0xbc, 0xad]),
            Ty::F(_) => self.b.push(0xbd),
            _ => self.extend(ty),
        }
    }

    /// Whether a signed result fits, as i32.
    fn fits(&mut self, op: Bin, a: Src, b: Src) {
        let i64 = Ty::I(64);
        if op != Bin::Muls {
            // The sign of the result is wrong exactly on overflow.
            let (code, x, y) = match op {
                Bin::Adds => (0x7c, None, b),
                _ => (0x7d, Some(b), a),
            };
            let sum = |g: &mut Self| {
                g.get(a);
                g.get(b);
                g.b.push(code);
            };
            self.get(a);
            match x {
                Some(x) => self.get(x),
                None => sum(self),
            }
            self.b.push(0x85);
            sum(self);
            self.get(y);
            self.b.extend([0x85, 0x83]);
            self.b.imm(0x42, 0);
            self.b.push(0x59);
            return;
        }
        // Small operands are common and need no division.
        for s in [a, b] {
            self.get(s);
            self.b.imm(0x42, 1 << 31);
            self.b.push(0x7c);
        }
        self.b.push(0x84);
        self.b.imm(0x42, 32);
        self.b.extend([0x88, 0x50, 0x04, 0x7f, 0x41, 1, 0x05]);
        self.get(b);
        self.b.extend([0x50, 0x04, 0x7f, 0x41, 1, 0x05]);
        self.cmp(Bin::Eq, i64, b, Src::K(u64::MAX));
        self.b.extend([0x04, 0x7f]);
        self.cmp(Bin::Ne, i64, a, Src::K(1 << 63));
        self.b.push(0x05);
        self.get(a);
        self.get(b);
        self.b.push(0x7e);
        self.get(b);
        self.b.push(0x7f);
        self.get(a);
        self.b.extend([0x51, 0x0b, 0x0b, 0x0b]);
    }

    // Comparisons leave i32 for guards and branches.
    #[inline(never)]
    fn cmp(&mut self, op: Bin, ty: Ty, a: Src, b: Src) {
        if matches!(op, Bin::Adds | Bin::Subs | Bin::Muls) {
            return self.fits(op, a, b);
        }
        self.value(a, ty);
        self.value(b, ty);
        let u = u8::from(!matches!(ty, Ty::I(_)));
        let code = if ty.float() {
            let base = if ty == Ty::F(32) { 0x5b } else { 0x61 };
            base + match op {
                Bin::Eq => 0,
                Bin::Ne => 1,
                Bin::Lt => 2,
                Bin::Gt => 3,
                Bin::Le => 4,
                Bin::Ge => 5,
                _ => unreachable!(),
            }
        } else {
            match op {
                Bin::Eq => 0x51,
                Bin::Ne => 0x52,
                Bin::Lt => 0x53 + u,
                Bin::Gt => 0x55 + u,
                Bin::Le => 0x57 + u,
                Bin::Ge => 0x59 + u,
                _ => unreachable!(),
            }
        };
        self.b.push(code);
    }

    fn binary(&mut self, op: Bin, ty: Ty, a: Src, b: Src) {
        use Bin::*;
        if op.compares() {
            self.cmp(op, ty, a, b);
            self.b.push(0xad);
        } else if ty.float() {
            // Wasm min/max order signed zeros but propagate NaNs. Select
            // the other operand if either input is unordered.
            let minmax = matches!(op, Min | Max);
            if minmax {
                self.get(a);
                self.get(b);
            }
            self.value(a, ty);
            self.value(b, ty);
            let base = if ty == Ty::F(32) { 0x92 } else { 0xa0 };
            self.b.push(
                base + match op {
                    Add => 0,
                    Sub => 1,
                    Mul => 2,
                    Div => 3,
                    Min => 4,
                    Max => 5,
                    _ => unreachable!(),
                },
            );
            self.bits(ty);
            if minmax {
                for s in [a, b] {
                    self.cmp(Ne, ty, s, s);
                    self.b.push(0x1b);
                }
            }
        } else if matches!(op, Min | Max) {
            self.get(a);
            self.get(b);
            self.cmp(if op == Min { Lt } else { Gt }, ty, a, b);
            self.b.push(0x1b);
        } else {
            self.get(a);
            self.get(b);
            let u = u8::from(!matches!(ty, Ty::I(_)));
            self.b.push(match op {
                Add => 0x7c,
                Sub => 0x7d,
                Mul => 0x7e,
                Div => 0x7f + u,
                Rem => 0x81 + u,
                And => 0x83,
                Or => 0x84,
                Xor => 0x85,
                Shl => 0x86,
                Shr => 0x87 + u,
                _ => unreachable!(),
            });
            self.extend(ty);
        }
    }

    fn unary(&mut self, op: Un, ty: Ty, a: Src) {
        use Un::*;
        if matches!(op, Bits | Natural) {
            return self.get(a);
        }
        if ty.float() {
            self.value(a, ty);
            let base = if ty == Ty::F(32) { 0x8b } else { 0x99 };
            self.b.push(
                base + match op {
                    Abs => 0,
                    Neg => 1,
                    Sqrt => 6,
                    _ => unreachable!(),
                },
            );
            self.bits(ty);
            return;
        }
        match op {
            Neg | Abs => {
                self.get(Src::K(0));
                self.get(a);
                self.b.push(0x7d);
                if op == Abs {
                    self.get(a);
                    self.cmp(Bin::Lt, Ty::I(64), a, Src::K(0));
                    self.b.push(0x1b);
                }
                self.extend(ty);
            }
            Not => {
                self.get(a);
                self.b.imm(0x42, if ty == Ty::Bool { 1 } else { u64::MAX });
                self.b.push(0x85);
                self.extend(ty);
            }
            Popcnt | Clz | Ctz => {
                let n = ty.bits();
                self.get(a);
                if n < 64 {
                    if op == Ctz {
                        self.b.imm(0x42, 1 << n);
                        self.b.push(0x84);
                    } else {
                        self.extend(Ty::U(n));
                    }
                }
                self.b.push(if op == Popcnt {
                    0x7b
                } else if op == Clz {
                    0x79
                } else {
                    0x7a
                });
                if n < 64 && op == Clz {
                    self.b.imm(0x42, u64::from(64 - n));
                    self.b.push(0x7d);
                }
            }
            Sqrt | Bits | Natural => unreachable!(),
        }
    }

    fn cast(&mut self, from: Ty, to: Ty, a: Src) {
        if to == Ty::Bool {
            self.cmp(Bin::Ne, from, a, Src::K(0));
            self.b.push(0xad);
            return;
        }
        self.value(a, from);
        match (from, to) {
            (Ty::F(64), Ty::F(32)) => self.b.push(0xb6),
            (Ty::F(32), Ty::F(64)) => self.b.push(0xbb),
            (Ty::F(_), Ty::F(_)) => {}
            (Ty::F(n), _) => {
                let u = u8::from(!matches!(to, Ty::I(_)));
                self.b.push(if n == 32 { 0xae } else { 0xb0 } + u);
            }
            (_, Ty::F(n)) => {
                let u = u8::from(!matches!(from, Ty::I(_)));
                self.b.push(if n == 32 { 0xb4 } else { 0xb9 } + u);
            }
            _ => {}
        }
        self.bits(to);
    }

    fn service(&mut self, name: &str) {
        let i = self
            .hosts
            .iter()
            .find(|h| h.0 == name.as_bytes())
            .unwrap()
            .1;
        self.b.ins(0x10, i);
    }

    fn pointer(&mut self, n: Src) {
        if self.arena {
            self.get(n);
            self.service("host_addr");
        } else {
            self.b.push(0xa7);
        }
    }

    fn host(&mut self, name: &str, args: &[Src], extra: &[u64], d: &[Reg]) {
        let &(_, index, params) = self.hosts.iter().find(|h| h.0 == name.as_bytes()).unwrap();
        assert_eq!(params.len(), args.len() + extra.len());
        for (i, (v, ty)) in args
            .iter()
            .copied()
            .chain(extra.iter().copied().map(Src::K))
            .zip(params)
            .enumerate()
        {
            self.get(v);
            if *ty == 0x7f {
                // Reads, and writes within an existing view, already fit.
                let n = match (name, i) {
                    ("host_copy", 2) | ("host_zero" | "host_read", 0) => args[1],
                    ("host_table", 0) => Src::K(32),
                    _ => Src::K(0),
                };
                self.pointer(n);
            }
        }
        self.b.ins(0x10, index);
        for (i, &r) in d.iter().enumerate() {
            if i > 0 {
                self.b.ins(0x23, self.more);
                self.b.extend([0x29, 3, 8 * (i as u8 - 1)]);
            }
            self.set(r);
        }
    }

    fn trap(&mut self, id: u32) {
        let (p, n) = self.traps[id as usize];
        self.host("host_trap", &[], &[p.into(), n], &[]);
        self.b.push(0);
    }

    fn addr(&mut self, base: Src, i: Src, ty: Ty) {
        self.get(base);
        if i != Src::K(0) {
            self.get(i);
            if size(ty) != 1 {
                self.b.imm(0x42, size(ty));
                self.b.push(0x7e);
            }
            self.b.push(0x7c);
        }
        self.pointer(Src::K(size(ty)));
    }

    // The dispatcher passes arguments and results in the same scratch space.
    fn send(&mut self, args: &[Src]) {
        for (i, &v) in args.iter().enumerate() {
            self.b.imm(0x41, self.scratch.into());
            self.get(v);
            self.b.extend([0x37, 3]);
            self.b.u(8 * i as u32);
        }
    }
    fn receive(&mut self, d: &[Reg]) {
        for (i, &r) in d.iter().enumerate() {
            self.b.imm(0x41, self.scratch.into());
            self.b.extend([0x29, 3]);
            self.b.u(8 * i as u32);
            self.set(r);
        }
    }
    fn save(&mut self, restore: bool) {
        self.b.ins(0x21, 0);
        for i in 1..self.next {
            self.b.ins(0x20, 0);
            if !restore {
                self.b.ins(0x20, i);
            }
            self.b.extend([if restore { 0x29 } else { 0x37 }, 3]);
            self.b.u(8 * (i - 1));
            if restore {
                self.b.ins(0x21, i);
            }
        }
    }

    fn function(&mut self, m: &Module, index: usize, code: &mut Vec<u8>) {
        let f = &m.funcs[index];
        let recursive = f.group != 0;
        let pc = if recursive { 0 } else { f.params.len() as u32 };
        self.next = pc + 1;
        if recursive {
            self.service("host_pc");
            self.b.ins(0x21, pc);
            self.b.ins(0x20, pc);
            self.b.extend([0x45, 4, 0x40]);
            self.receive(&f.params);
            self.b.push(0x0b);
            // A backward edge can read a register first written after a call.
            for op in &f.ops {
                writes(op, |r| {
                    self.local(r);
                });
            }
        } else {
            for (i, &r) in f.params.iter().enumerate() {
                self.locals[r as usize] = i as u32;
            }
        }

        // Only jump targets need switch entries. Fallthrough simply
        // leaves a block, without re-entering the dispatch loop.
        // Odd labels resume a suspended call before the next jump target.
        let mut labels = vec![0; 2 * f.ops.len() + 1];
        for (k, op) in f.ops.iter().enumerate() {
            match op {
                Op::Jump { to } | Op::Branch { to, .. } => labels[2 * *to as usize] = 1,
                Op::Call { f, .. } if recursive && m.funcs[*f as usize].group != 0 => {
                    labels[2 * k + 1] = 1
                }
                _ => {}
            }
        }
        let dispatch = labels.contains(&1);
        let mut depth = 0;
        if dispatch {
            labels[0] = 1;
            self.b.extend([3, 0x40]);
            for l in &mut labels {
                if *l != 0 {
                    depth += 1;
                    *l = depth;
                    self.b.extend([2, 0x40]);
                }
            }
            self.b.ins(0x20, pc);
            self.b.ins(0x0e, depth - 1);
            for k in 0..depth {
                self.b.u(k);
            }
        }
        for (k, op) in f.ops.iter().enumerate() {
            if labels[2 * k] != 0 {
                self.b.push(0x0b);
                depth -= 1;
            }
            match *op {
                Op::Set { d, s } => {
                    self.get(s);
                    self.set(d);
                }
                Op::Bin { op, ty, d, a, b } => {
                    self.binary(op, ty, a, b);
                    self.set(d);
                }
                Op::Un { op, ty, d, a } => {
                    self.unary(op, ty, a);
                    self.set(d);
                }
                Op::Cast { from, to, d, a } => {
                    self.cast(from, to, a);
                    self.set(d);
                }
                Op::Guard { op, ty, a, b, trap } => {
                    self.cmp(op, ty, a, b);
                    self.b.extend([0x45, 4, 0x40]);
                    self.trap(trap);
                    self.b.push(0x0b);
                }
                Op::Jump { to } | Op::Branch { to, .. } => {
                    self.b.imm(0x41, (labels[2 * to as usize] - 1).into());
                    self.b.ins(0x21, pc);
                    if let Op::Branch {
                        op, ty, a, b, when, ..
                    } = *op
                    {
                        self.cmp(op, ty, a, b);
                        if !when {
                            self.b.push(0x45);
                        }
                        self.b.ins(0x0d, depth);
                    } else {
                        self.b.ins(0x0c, depth);
                    }
                }
                Op::Addr { d, at, data } => {
                    let p = if data { self.data } else { self.storage };
                    self.b.imm(0x42, u64::from(p + at));
                    self.set(d);
                }
                Op::Load { ty, d, base, i } => {
                    self.addr(base, i, ty);
                    let op = match ty {
                        Ty::I(8) => 0x30,
                        Ty::I(16) => 0x32,
                        Ty::I(32) => 0x34,
                        _ => match ty.bits() {
                            8 => 0x31,
                            16 => 0x33,
                            32 => 0x35,
                            _ => 0x29,
                        },
                    };
                    self.b.extend([op, 0, 0]);
                    self.set(d);
                }
                Op::Store { ty, base, i, v } => {
                    self.addr(base, i, ty);
                    self.get(v);
                    let op = match ty.bits() {
                        8 => 0x3c,
                        16 => 0x3d,
                        32 => 0x3e,
                        _ => 0x37,
                    };
                    self.b.extend([op, 0, 0]);
                }
                Op::Call { f, ref args, ref d } if m.funcs[f as usize].group != 0 => {
                    self.send(args);
                    if recursive {
                        for v in [index as u32 + 1, labels[2 * k + 1] - 1, 8 * (self.next - 1)] {
                            self.b.imm(0x41, v.into());
                        }
                        self.service("host_save");
                        self.save(false);
                        self.b.imm(0x41, (f + 1).into());
                        self.b.extend([0x0f, 0x0b]);
                        depth -= 1;
                        self.service("host_saved");
                        self.save(true);
                    } else {
                        // A zero return address stops this invocation of the dispatcher.
                        self.b.extend([0x41, 0, 0x41, 0, 0x41, 0]);
                        self.service("host_save");
                        self.b.push(0x1a);
                        self.b.imm(0x41, (f + 1).into());
                        self.b.ins(0x10, self.first + m.funcs.len() as u32 + 1);
                    }
                    self.receive(d);
                }
                Op::Call { f, ref args, ref d } => {
                    for &s in args {
                        self.get(s);
                    }
                    self.b.ins(0x10, self.first + f);
                    for &r in d.iter().rev() {
                        self.set(r);
                    }
                }
                Op::Host { h, ref args, ref d } => {
                    let (name, extra) = h.abi(false);
                    self.host(name, args, &extra, d);
                }
                Op::Ret { ref v } if recursive => {
                    self.send(v);
                    self.service("host_resume");
                    self.b.push(0x0f);
                }
                Op::Ret { ref v } => {
                    for &s in v {
                        self.get(s);
                    }
                    self.b.push(0x0f);
                }
                Op::Trap { trap } => self.trap(trap),
                Op::Exit { v } => {
                    self.host("host_exit", &[v], &[], &[]);
                    self.b.push(0);
                }
            }
        }
        if dispatch {
            if depth != 0 {
                self.b.push(0x0b);
            }
            self.b.push(0x0b);
        }
        self.b.extend([0, 0x0b]);
        let mut locals = vec![2, 1, 0x7f];
        locals.u(self.next - pc - 1);
        locals.push(0x7e);
        code.u((locals.len() + self.b.len()) as u32);
        code.extend(locals);
        code.append(&mut self.b);
    }
}

// Read only the trusted, embedded runtime. Its imports are all functions
// and it defines one unbounded memory. Preserve every existing index.
pub fn compile(m: &Module, limit: Option<u64>) -> Vec<u8> {
    let mut src = &HOST[8..];
    let mut sections = [&[][..]; 12];
    while !src.is_empty() {
        let id = uint(&mut src);
        sections[id as usize] = blob(&mut src);
    }
    let mut imports = sections[2];
    let imports = uint(&mut imports);
    let mut types = sections[1];
    let nt = uint(&mut types);
    let mut sigs = Vec::new();
    for _ in 0..nt {
        assert_eq!(uint(&mut types), 0x60);
        sigs.push(blob(&mut types));
        blob(&mut types);
    }
    let mut funcs = sections[3];
    let first = imports + uint(&mut funcs);
    let mut signatures = Vec::new();
    while !funcs.is_empty() {
        signatures.push(sigs[uint(&mut funcs) as usize]);
    }
    let mut exports = sections[7];
    let mut hosts = Vec::new();
    let mut more = 0;
    for _ in 0..uint(&mut exports) {
        let name = blob(&mut exports);
        let kind = uint(&mut exports);
        let id = uint(&mut exports);
        if kind == 0 {
            hosts.push((name, id, signatures[(id - imports) as usize]));
        } else if name == b"host_more" {
            more = id;
        }
    }

    let mut mem = sections[5];
    assert_eq!((uint(&mut mem), uint(&mut mem)), (1, 0));
    let data = uint(&mut mem) << 16;
    let mut bytes = m.data.clone();
    let mut traps = Vec::new();
    for text in &m.traps {
        traps.push((data + bytes.len() as u32, text.len() as u64 + 1));
        bytes.extend(text.as_bytes());
        bytes.push(b'\n');
    }
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    let areas = data + bytes.len() as u32;
    for a in &m.areas {
        bytes.extend(a.start.to_le_bytes());
        bytes.extend(a.shift.to_le_bytes());
        bytes.extend(a.frame.to_le_bytes());
        bytes.extend([0; 8]);
    }
    let storage = (data + bytes.len() as u32).next_multiple_of(16);
    let scratch = (storage + m.storage).next_multiple_of(8);
    let mut width = 0;
    let mut g = Gen {
        b: Vec::new(),
        hosts,
        more,
        first,
        data,
        storage,
        scratch,
        arena: !m.areas.is_empty(),
        traps,
        locals: vec![u32::MAX; m.regs.len()],
        next: 0,
    };
    let mut types = Vec::new();
    let mut funcs = Vec::new();
    let mut code = Vec::new();
    for (i, f) in m.funcs.iter().enumerate() {
        types.push(0x60);
        if f.group != 0 {
            width = width.max(f.params.len()).max(f.returns.len());
            types.extend([0, 1, 0x7f]);
        } else {
            for n in [f.params.len(), f.returns.len()] {
                types.u(n as u32);
                types.resize(types.len() + n, 0x7e);
            }
        }
        funcs.u(nt + i as u32);
        g.function(m, i, &mut code);
    }

    let count = m.funcs.len() as u32;
    types.extend([0x60, 0, 0]);
    funcs.u(nt + count);
    g.b.push(0);
    let args = m.funcs.iter().flat_map(|f| &f.ops).any(|op| {
        matches!(
            op,
            Op::Host {
                h: Host::Arg | Host::ArgCount,
                ..
            }
        )
    });
    g.host(
        "host_start",
        &[],
        &[limit.unwrap_or(u64::MAX), args.into()],
        &[],
    );
    if g.arena {
        for v in [areas, m.areas.len() as u32, storage] {
            g.b.imm(0x41, v.into());
        }
        g.service("host_areas");
    }
    g.b.ins(0x10, first + m.entry);
    g.service("host_exit");
    g.b.push(0x0b);
    code.blob(&g.b);

    if width != 0 {
        types.extend([0x60, 1, 0x7f, 0]);
        funcs.u(nt + count + 1);
        g.b.clear();
        g.b.extend([0, 3, 0x40]);
        for (i, f) in m.funcs.iter().enumerate() {
            if f.group != 0 {
                g.b.ins(0x20, 0);
                g.b.imm(0x41, i as u64 + 1);
                g.b.extend([0x46, 4, 0x40]);
                g.b.ins(0x10, first + i as u32);
                g.b.extend([0x21, 0, 0x0c, 1, 0x0b]);
            }
        }
        g.b.extend([0x0b, 0x0b]);
        code.blob(&g.b);
    }
    let mut out = HOST[..8].to_vec();
    for (id, mut s) in sections.into_iter().enumerate() {
        if s.is_empty() {
            continue;
        }
        let mut part = Vec::new();
        match id {
            1 | 3 | 10 => {
                part.u(uint(&mut s) + count + 1 + u32::from(width != 0));
                part.extend(s);
                part.extend(match id {
                    1 => &types,
                    3 => &funcs,
                    _ => &code,
                });
            }
            5 => {
                part.extend([1, 0]);
                part.u((scratch + 8 * width as u32).div_ceil(65536));
            }
            7 => {
                part.extend(b"\x02\x06memory\x02\0\x06_start\0");
                part.u(first + count);
            }
            11 => {
                part.u(uint(&mut s) + 1);
                part.extend(s);
                part.push(0);
                part.imm(0x41, data.into());
                part.push(0x0b);
                part.blob(&bytes);
            }
            _ => part.extend(s),
        }
        out.push(id as u8);
        out.blob(&part);
    }
    out
}
