//! x64 instruction encoding for the built-in code generator.
use crate::link::{REL32, Reloc};

pub const RAX: u8 = 0;
pub const RCX: u8 = 1;
pub const RDX: u8 = 2;
pub const RSP: u8 = 4;

/// An operand that instructions can read or write in place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rm {
    Reg(u8),
    /// base + index * 2^shift + offset
    Mem(u8, Option<(u8, u8)>, i32),
    /// A linker symbol plus an offset, addressed relative to the code.
    Sym(u32, i32),
}

/// Condition codes as the processor numbers them. Flipping the lowest bit
/// inverts a condition.
pub mod cc {
    pub const O: u8 = 0;
    pub const NO: u8 = 1;
    pub const B: u8 = 2;
    pub const AE: u8 = 3;
    pub const E: u8 = 4;
    pub const NE: u8 = 5;
    pub const BE: u8 = 6;
    pub const A: u8 = 7;
    pub const S: u8 = 8;
    pub const P: u8 = 10;
    pub const NP: u8 = 11;
    pub const L: u8 = 12;
    pub const GE: u8 = 13;
    pub const LE: u8 = 14;
    pub const G: u8 = 15;
}

/// Two-operand arithmetic, numbered as in the immediate encoding.
#[derive(Clone, Copy, PartialEq)]
pub enum Alu {
    Add = 0,
    Or = 1,
    Adc = 2,
    And = 4,
    Sub = 5,
    Xor = 6,
    Cmp = 7,
}

#[derive(Clone, Copy)]
pub enum Shift {
    Rol = 0,
    Shl = 4,
    Shr = 5,
    Sar = 7,
}

#[derive(Default)]
pub struct Asm {
    pub code: Vec<u8>,
    pub relocs: Vec<Reloc>,
    edges: Vec<(u64, u64)>,
    /// Position, length and alignment of each padding.
    pads: Vec<(usize, usize, usize)>,
}

impl Asm {
    #[inline(never)]
    fn u32(&mut self, v: u32) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    /// One instruction with a ModRM operand. `after` counts the immediate
    /// bytes that follow it, which code-relative addresses must skip.
    #[allow(clippy::too_many_arguments)]
    fn raw(&mut self, prefix: u8, wide: bool, op: &[u8], reg: u8, rm: Rm, bytes: bool, after: u16) {
        if prefix != 0 {
            self.code.push(prefix);
        }
        let (x, b) = match rm {
            Rm::Reg(r) => (0, r),
            Rm::Mem(b, i, _) => (i.map_or(0, |i| i.0), b),
            Rm::Sym(..) => (0, 0),
        };
        let mut rex = u8::from(wide) << 3 | reg >> 3 << 2 | x >> 3 << 1 | b >> 3;
        // Without a prefix, 4 to 7 name the second byte of the first registers.
        if bytes && (reg > 3 || matches!(rm, Rm::Reg(4..))) {
            rex |= 0x40;
        }
        if rex != 0 {
            self.code.push(0x40 | rex);
        }
        self.code.extend_from_slice(op);
        let reg = (reg & 7) << 3;
        match rm {
            Rm::Reg(r) => self.code.push(0xc0 | reg | r & 7),
            Rm::Sym(symbol, at) => {
                self.code.push(reg | 5);
                self.relocs.push(Reloc {
                    at: self.code.len() as u32,
                    symbol,
                    kind: REL32 + after,
                });
                self.u32(at as u32);
            }
            Rm::Mem(base, index, at) => {
                let small = i8::try_from(at).is_ok();
                let mode = if at == 0 && base & 7 != 5 {
                    0
                } else if small {
                    0x40
                } else {
                    0x80
                };
                if index.is_some() || base & 7 == RSP {
                    self.code.push(mode | reg | 4);
                    let (i, s) = index.unwrap_or((RSP, 0));
                    self.code.push(s << 6 | (i & 7) << 3 | base & 7);
                } else {
                    self.code.push(mode | reg | base & 7);
                }
                match mode {
                    0 => {}
                    0x40 => self.code.push(at as u8),
                    _ => self.u32(at as u32),
                }
            }
        }
    }
    #[inline(never)]
    fn op(&mut self, wide: bool, op: &[u8], reg: u8, rm: Rm) {
        self.raw(0, wide, op, reg, rm, false, 0);
    }

    // Moves.
    #[inline(never)]
    pub fn load(&mut self, d: u8, s: Rm) {
        if s != Rm::Reg(d) {
            self.op(true, &[0x8b], d, s);
        }
    }
    #[inline(never)]
    pub fn store(&mut self, d: Rm, s: u8) {
        self.op(true, &[0x89], s, d);
    }
    #[inline(never)]
    pub fn lea(&mut self, wide: bool, d: u8, s: Rm) {
        self.op(wide, &[0x8d], d, s);
    }
    pub fn imm(&mut self, d: u8, v: u64) {
        if v == 0 {
            // Keeps the flags, unlike the shorter exclusive or.
            self.code.extend(if d > 7 { &[0x41][..] } else { &[] });
            self.code.push(0xb8 | d & 7);
            self.u32(0);
        } else if u32::try_from(v).is_ok() {
            self.code.extend(if d > 7 { &[0x41][..] } else { &[] });
            self.code.push(0xb8 | d & 7);
            self.u32(v as u32);
        } else if i32::try_from(v as i64).is_ok() {
            self.op(true, &[0xc7], 0, Rm::Reg(d));
            self.u32(v as u32);
        } else {
            self.code.extend([0x48 | d >> 3, 0xb8 | d & 7]);
            self.code.extend_from_slice(&v.to_le_bytes());
        }
    }
    /// Store a sign-extended constant of 1, 2, 4 or 8 bytes.
    pub fn store_imm(&mut self, size: u8, d: Rm, v: i32) {
        let prefix = if size == 2 { 0x66 } else { 0 };
        let op = if size == 1 { 0xc6 } else { 0xc7 };
        self.raw(
            prefix,
            size == 8,
            &[op],
            0,
            d,
            false,
            u16::from(size.min(4)),
        );
        self.code
            .extend_from_slice(&v.to_le_bytes()[..usize::from(size.min(4))]);
    }
    /// Store the low 1, 2, 4 or 8 bytes.
    pub fn store_low(&mut self, size: u8, d: Rm, s: u8) {
        let prefix = if size == 2 { 0x66 } else { 0 };
        let op = if size == 1 { 0x88 } else { 0x89 };
        self.raw(prefix, size == 8, &[op], s, d, size == 1, 0);
    }
    /// Read the low bits of an operand as a canonical value.
    pub fn extend(&mut self, d: u8, s: Rm, bits: u8, signed: bool) {
        match (bits, signed) {
            (8, false) => self.raw(0, false, &[0x0f, 0xb6], d, s, matches!(s, Rm::Reg(_)), 0),
            (16, false) => self.op(false, &[0x0f, 0xb7], d, s),
            (32, false) => self.op(false, &[0x8b], d, s),
            (8, true) => self.raw(0, true, &[0x0f, 0xbe], d, s, false, 0),
            (16, true) => self.op(true, &[0x0f, 0xbf], d, s),
            (32, true) => self.op(true, &[0x63], d, s),
            _ => self.load(d, s),
        }
    }
    pub fn swap(&mut self, a: u8, b: u8) {
        self.op(true, &[0x87], a, Rm::Reg(b));
    }

    // Integer arithmetic.
    #[inline(never)]
    pub fn alu(&mut self, wide: bool, op: Alu, d: u8, s: Rm) {
        self.op(wide, &[(op as u8) << 3 | 3], d, s);
    }
    pub fn cmp_byte(&mut self, src: Rm, value: u8) {
        self.raw(0, false, &[0x80], 7, src, false, 1);
        self.code.push(value);
    }
    pub fn add_byte(&mut self, d: u8, src: Rm) {
        self.raw(0, false, &[2], d, src, true, 0);
    }
    pub fn alu_imm(&mut self, wide: bool, op: Alu, d: Rm, v: i32) {
        if let Ok(small) = i8::try_from(v) {
            self.raw(0, wide, &[0x83], op as u8, d, false, 1);
            self.code.push(small as u8);
        } else {
            self.raw(0, wide, &[0x81], op as u8, d, false, 4);
            self.u32(v as u32);
        }
    }
    /// A read-modify-write on memory.
    pub fn alu_to(&mut self, op: Alu, d: Rm, s: u8) {
        self.op(true, &[(op as u8) << 3 | 1], s, d);
    }
    pub fn bt(&mut self, bits: u8, index: u8) {
        self.op(true, &[0x0f, 0xa3], index, Rm::Reg(bits));
    }
    pub fn test(&mut self, a: u8, b: u8) {
        self.op(true, &[0x85], a, Rm::Reg(b));
    }
    pub fn imul(&mut self, wide: bool, d: u8, s: Rm) {
        self.op(wide, &[0x0f, 0xaf], d, s);
    }
    pub fn imul_imm(&mut self, wide: bool, d: u8, s: Rm, v: i32) {
        if let Ok(small) = i8::try_from(v) {
            self.raw(0, wide, &[0x6b], d, s, false, 1);
            self.code.push(small as u8);
        } else {
            self.raw(0, wide, &[0x69], d, s, false, 4);
            self.u32(v as u32);
        }
    }
    /// Unary group: 2 not, 3 neg, 4 mul, 6 div, 7 idiv.
    pub fn unary(&mut self, wide: bool, op: u8, d: Rm) {
        self.op(wide, &[0xf7], op, d);
    }
    /// Spread the sign of rax over rdx.
    pub fn sign(&mut self, wide: bool) {
        self.code
            .extend(if wide { &[0x48, 0x99][..] } else { &[0x99] });
    }
    pub fn shift(&mut self, wide: bool, op: Shift, d: u8, by: Option<u8>) {
        match by {
            Some(0) => {}
            Some(1) => self.op(wide, &[0xd1], op as u8, Rm::Reg(d)),
            Some(n) => {
                self.op(wide, &[0xc1], op as u8, Rm::Reg(d));
                self.code.push(n);
            }
            None => self.op(wide, &[0xd3], op as u8, Rm::Reg(d)),
        }
    }
    /// Bit scan: 0xbc forward, 0xbd reverse. A zero operand sets the zero flag.
    pub fn scan(&mut self, op: u8, d: u8, s: Rm) {
        self.op(true, &[0x0f, op], d, s);
    }
    pub fn popcnt(&mut self, d: u8, s: Rm) {
        self.raw(0xf3, true, &[0x0f, 0xb8], d, s, false, 0);
    }
    pub fn cmov(&mut self, c: u8, d: u8, s: Rm) {
        self.op(true, &[0x0f, 0x40 | c], d, s);
    }
    pub fn setcc(&mut self, c: u8, d: u8) {
        self.raw(0, false, &[0x0f, 0x90 | c], 0, Rm::Reg(d), true, 0);
    }

    // Scalar floating point. `f` is the prefix: f2 for f64 and f3 for f32.
    pub fn sse(&mut self, f: u8, op: u8, d: u8, s: Rm) {
        self.raw(f, false, &[0x0f, op], d, s, false, 0);
    }
    pub fn load_float(&mut self, f: u8, d: u8, s: Rm) {
        match s {
            Rm::Reg(r) if r == d => {}
            Rm::Reg(_) => self.op(false, &[0x0f, 0x28], d, s),
            _ => self.sse(f, 0x10, d, s),
        }
    }
    pub fn store_float(&mut self, f: u8, d: Rm, s: u8) {
        self.sse(f, 0x11, s, d);
    }
    /// Unordered comparison into the flags.
    pub fn compare_float(&mut self, f: u8, a: u8, b: Rm) {
        self.raw(
            if f == 0xf2 { 0x66 } else { 0 },
            false,
            &[0x0f, 0x2e],
            a,
            b,
            false,
            0,
        );
    }
    /// Bitwise operation on whole registers: 54 and, 56 or, 57 exclusive or.
    pub fn bits(&mut self, op: u8, d: u8, s: u8) {
        self.op(false, &[0x0f, op], d, Rm::Reg(s));
    }
    /// Between integer registers or memory and float registers.
    pub fn int_to_float(&mut self, f: u8, d: u8, s: Rm) {
        self.raw(f, true, &[0x0f, 0x2a], d, s, false, 0);
    }
    pub fn float_to_int(&mut self, f: u8, d: u8, s: Rm) {
        self.raw(f, true, &[0x0f, 0x2c], d, s, false, 0);
    }
    pub fn float_bits(&mut self, wide: bool, d: u8, float: u8) {
        self.raw(0x66, wide, &[0x0f, 0x7e], float, Rm::Reg(d), false, 0);
    }
    pub fn bits_float(&mut self, float: u8, s: u8) {
        self.raw(0x66, true, &[0x0f, 0x6e], float, Rm::Reg(s), false, 0);
    }
    /// Whole register, unaligned.
    pub fn save(&mut self, d: Rm, s: u8) {
        self.op(false, &[0x0f, 0x11], s, d);
    }
    pub fn restore(&mut self, d: u8, s: Rm) {
        self.op(false, &[0x0f, 0x10], d, s);
    }

    // Control flow. Each returns the place of its distance.
    #[inline(never)]
    pub fn jump(&mut self) -> usize {
        self.code.push(0xe9);
        self.u32(0);
        self.code.len() - 4
    }
    #[inline(never)]
    pub fn branch(&mut self, c: u8) -> usize {
        self.code.extend([0x0f, 0x80 | c]);
        self.u32(0);
        self.code.len() - 4
    }
    pub fn call(&mut self) -> usize {
        self.code.push(0xe8);
        self.u32(0);
        self.code.len() - 4
    }
    pub fn call_symbol(&mut self, symbol: u32) {
        let at = self.call() as u32;
        self.relocs.push(Reloc {
            at,
            symbol,
            kind: REL32,
        });
    }
    /// Load the word that each Windows thread has for the program.
    pub fn own(&mut self, d: u8) {
        self.code
            .extend([0x65, 0x48 | (d >> 3) << 2, 0x8b, 4 | (d & 7) << 3, 0x25]);
        self.u32(40);
    }
    /// Call through the address that the loader stores at the symbol.
    pub fn call_import(&mut self, symbol: u32) {
        self.op(false, &[0xff], 2, Rm::Sym(symbol, 0));
    }
    pub fn point(&mut self, at: usize, to: usize) {
        self.edges.push((at as u64, to as u64));
    }
    /// Shorten local branches once all destinations are known, and give the
    /// loops their alignment back. Calls still use rel32.
    pub fn finish(&mut self, code: u32) {
        super::arrange(&mut self.edges);
        let pads = std::mem::take(&mut self.pads);
        // Padding can grow when the code before it gets shorter.
        let growth = |a: usize, b: usize| {
            let first = pads.partition_point(|(at, len, _)| at + len <= a.min(b));
            let inside = &pads[first..pads.partition_point(|p| p.0 <= a.max(b))];
            inside.iter().map(|(_, len, n)| n - 1 - len).sum::<usize>()
        };
        let mut moved: Vec<(usize, usize)> = Vec::new();
        let mut short = Vec::new();
        let mut removed = 0;
        let mut next = pads.iter().peekable();
        let mut pad = |removed: &mut usize, moved: &mut Vec<(usize, usize)>, until: usize| {
            while let Some(&&(at, len, n)) = next.peek()
                && at < until
            {
                let now = at - *removed;
                *removed += len;
                *removed -= now.next_multiple_of(n) - now;
                moved.push((at + len, *removed));
                next.next();
            }
        };
        for &(at, to) in &self.edges {
            let (at, to) = (at as usize, to as usize);
            pad(&mut removed, &mut moved, at);
            let op = self.code[at - 1];
            let far = to.abs_diff(at + 4);
            let fits = op != 0xe8 && far < 128 && far + growth(at, to) < 128;
            if fits {
                removed += if op == 0xe9 { 3 } else { 4 };
                moved.push((at + 4, removed));
            }
            short.push(fits);
        }
        pad(&mut removed, &mut moved, usize::MAX);
        let pos = |at: usize| {
            let i = moved.partition_point(|&(end, _)| end <= at);
            if i == 0 { at } else { at - moved[i - 1].1 }
        };
        for r in &mut self.relocs {
            let at = r.at as usize;
            if r.symbol == code {
                // A worker's address is an offset in this same section.
                let v = &mut self.code[at..at + 4];
                let target = u32::from_le_bytes(v[..].try_into().unwrap());
                v.copy_from_slice(&(pos(target as usize) as u32).to_le_bytes());
            }
            r.at = pos(at) as u32;
        }
        let mut out = Vec::with_capacity(self.code.len());
        let mut from = 0;
        let mut next = pads.iter().peekable();
        let edges = self.edges.iter().zip(short).map(Some).chain([None]);
        for edge in edges {
            let until = edge.map_or(usize::MAX, |e| e.0.0 as usize);
            while let Some(&&(at, len, n)) = next.peek()
                && at < until
            {
                out.extend_from_slice(&self.code[from..at]);
                fill(&mut out, n);
                from = at + len;
                next.next();
            }
            let Some((&(at, to), fits)) = edge else { break };
            let at = at as usize;
            let op = self.code[at - 1];
            // Padding can follow, so the branch's own end is not `pos` of it.
            let to = pos(to as usize) as i64;
            if fits {
                let n = if op == 0xe9 { 1 } else { 2 };
                out.extend_from_slice(&self.code[from..at - n]);
                out.push(if op == 0xe9 { 0xeb } else { op - 0x10 });
                out.push((to - out.len() as i64 - 1) as u8);
            } else {
                out.extend_from_slice(&self.code[from..at]);
                let d = to - out.len() as i64 - 4;
                out.extend_from_slice(&(d as i32).to_le_bytes());
            }
            from = at + 4;
        }
        out.extend_from_slice(&self.code[from..]);
        self.code = out;
    }

    /// Make a distance lead to the next instruction.
    pub fn here(&mut self, at: usize) {
        self.point(at, self.code.len());
    }
    /// Start a function or a loop at a multiple of `n`, a power of two.
    pub fn align(&mut self, n: usize) {
        let at = self.code.len();
        fill(&mut self.code, n);
        self.pads.push((at, self.code.len() - at, n));
    }
}

fn fill(code: &mut Vec<u8>, n: usize) {
    const NOPS: [&[u8]; 9] = [
        &[0x90],
        &[0x66, 0x90],
        &[0x0f, 0x1f, 0],
        &[0x0f, 0x1f, 0x40, 0],
        &[0x0f, 0x1f, 0x44, 0, 0],
        &[0x66, 0x0f, 0x1f, 0x44, 0, 0],
        &[0x0f, 0x1f, 0x80, 0, 0, 0, 0],
        &[0x0f, 0x1f, 0x84, 0, 0, 0, 0, 0],
        &[0x66, 0x0f, 0x1f, 0x84, 0, 0, 0, 0, 0],
    ];
    let mut room = code.len().next_multiple_of(n) - code.len();
    while room > 0 {
        let k = room.min(9);
        code.extend_from_slice(NOPS[k - 1]);
        room -= k;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_jumps_keep_the_alignment() {
        for lead in 0..40 {
            let mut a = Asm::default();
            a.code.resize(lead, 0xcc);
            let skip = a.jump();
            a.code.push(0xcc);
            a.here(skip);
            a.align(32);
            let top = a.code.len();
            a.code.resize(top + 107, 0xaa);
            let back = a.jump();
            a.point(back, top);
            a.align(16);
            a.code.push(0xbb);
            a.finish(0);
            let top = a.code.iter().position(|&b| b == 0xaa).unwrap();
            assert_eq!(top % 32, 0);
            assert_eq!((a.code[lead], a.code[lead + 2]), (0xeb, 0xcc));
            // Before or after the padding, both is right.
            let to = lead + 2 + a.code[lead + 1] as usize;
            assert!(to == lead + 3 || to == top);
            assert_eq!(a.code[top + 107..top + 109], [0xeb, 147]);
            assert_eq!(a.code.iter().position(|&b| b == 0xbb).unwrap() % 16, 0);
        }
    }
}
