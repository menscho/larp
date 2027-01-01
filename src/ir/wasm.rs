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

    // Comparisons leave i32 for guards and branches.
    #[inline(never)]
    fn cmp(&mut self, op: Bin, ty: Ty, a: Src, b: Src) {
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
        if op == Bits {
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
            Sqrt | Bits => unreachable!(),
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

    fn host(&mut self, name: &str, args: &[Src], extra: &[u64], d: &[Reg]) {
        let &(_, index, params) = self.hosts.iter().find(|h| h.0 == name.as_bytes()).unwrap();
        assert_eq!(params.len(), args.len() + extra.len());
        for (v, ty) in args
            .iter()
            .copied()
            .chain(extra.iter().copied().map(Src::K))
            .zip(params)
        {
            self.get(v);
            if *ty == 0x7f {
                self.b.push(0xa7);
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
        self.b.push(0xa7);
        if i != Src::K(0) {
            self.get(i);
            self.b.push(0xa7);
            if size(ty) != 1 {
                self.b.imm(0x41, size(ty));
                self.b.push(0x6c);
            }
            self.b.push(0x6a);
        }
    }

    fn function(&mut self, f: &Func, code: &mut Vec<u8>) {
        let pc = f.params.len() as u32;
        self.next = pc + 1;
        for (i, &r) in f.params.iter().enumerate() {
            self.locals[r as usize] = i as u32;
        }

        // Only jump targets need switch entries. Fallthrough simply
        // leaves a block, without re-entering the dispatch loop.
        let mut labels = vec![0; f.ops.len() + 1];
        for op in &f.ops {
            if let Op::Jump { to } | Op::Branch { to, .. } = op {
                labels[*to as usize] = 1;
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
            if labels[k] != 0 {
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
                    self.b.imm(0x41, (labels[to as usize] - 1).into());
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
    let storage = (data + bytes.len() as u32).next_multiple_of(16);
    let mut g = Gen {
        b: Vec::new(),
        hosts,
        more,
        first,
        data,
        storage,
        traps,
        locals: vec![u32::MAX; m.regs.len()],
        next: 0,
    };
    let mut types = Vec::new();
    let mut funcs = Vec::new();
    let mut code = Vec::new();
    for (i, f) in m.funcs.iter().enumerate() {
        types.push(0x60);
        for n in [f.params.len(), f.returns.len()] {
            types.u(n as u32);
            types.resize(types.len() + n, 0x7e);
        }
        funcs.u(nt + i as u32);
        g.function(f, &mut code);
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
    g.b.ins(0x10, first + m.entry);
    g.b.ins(
        0x10,
        g.hosts.iter().find(|h| h.0 == b"host_exit").unwrap().1,
    );
    g.b.push(0x0b);
    code.blob(&g.b);

    let mut out = HOST[..8].to_vec();
    for (id, mut s) in sections.into_iter().enumerate() {
        if s.is_empty() {
            continue;
        }
        let mut part = Vec::new();
        match id {
            1 | 3 | 10 => {
                part.u(uint(&mut s) + count + 1);
                part.extend(s);
                part.extend(match id {
                    1 => &types,
                    3 => &funcs,
                    _ => &code,
                });
            }
            5 => {
                part.extend([1, 0]);
                part.u((storage + m.storage).div_ceil(65536));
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
