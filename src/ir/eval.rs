//! Run a register program inside the compiler, with fixed memory, bounded
//! work and no access to the system. Input and output are byte buffers.
use super::*;
use std::collections::VecDeque;

#[derive(Clone, Copy)]
pub struct Limits {
    pub fuel: u64,
    pub output: usize,
    pub storage: u32,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel: 10_000_000,
            output: 65536,
            storage: 256 << 20,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum End {
    /// The program returned or trapped with this status.
    Exit(i32),
    Fuel,
    /// The program needs this function of a library.
    Native(u32),
    Output,
    #[default]
    Storage,
}

#[derive(Default)]
pub struct Outcome {
    pub end: End,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
    pub steps: u64,
    /// Whether the program asked for input. Its output then depends on it.
    pub read: bool,
}

/// One instruction of the loop, with common pairs joined into one step.
enum Ins {
    Set {
        d: Reg,
        s: Src,
    },
    Bin {
        op: Bin,
        ty: Ty,
        d: Reg,
        a: Src,
        b: Src,
    },
    Un {
        op: Un,
        ty: Ty,
        d: Reg,
        a: Src,
    },
    Cast {
        from: Ty,
        to: Ty,
        d: Reg,
        a: Src,
    },
    Guard {
        op: Bin,
        ty: Ty,
        a: Src,
        b: Src,
        trap: u32,
    },
    Jump {
        to: u32,
    },
    Branch {
        op: Bin,
        ty: Ty,
        a: Src,
        b: Src,
        when: bool,
        to: u32,
    },
    Addr {
        d: Reg,
        at: u32,
        data: bool,
    },
    Load {
        ty: Ty,
        d: Reg,
        base: Src,
        i: Src,
    },
    Store {
        ty: Ty,
        base: Src,
        i: Src,
        v: Src,
    },
    Call {
        f: u32,
        args: Box<[Src]>,
        d: Box<[Reg]>,
    },
    Host {
        h: Host,
        args: Box<[Src]>,
        d: Box<[Reg]>,
    },
    Ret {
        v: Box<[Src]>,
    },
    Trap {
        trap: u32,
    },
    Exit {
        v: Src,
    },
    /// A binary operation followed by a test of its result.
    BinBranch {
        bop: Bin,
        bty: Ty,
        d: Reg,
        ba: Src,
        bb: Src,
        op: Bin,
        ty: Ty,
        a: Src,
        b: Src,
        when: bool,
        to: u32,
    },
    BinGuard {
        bop: Bin,
        bty: Ty,
        d: Reg,
        ba: Src,
        bb: Src,
        op: Bin,
        ty: Ty,
        a: Src,
        b: Src,
        trap: u32,
    },
    /// A binary operation whose result is stored.
    BinStore {
        bop: Bin,
        bty: Ty,
        d: Reg,
        ba: Src,
        bb: Src,
        ty: Ty,
        base: Src,
        i: Src,
    },
    /// A cast whose result is stored.
    CastStore {
        from: Ty,
        to: Ty,
        d: Reg,
        a: Src,
        ty: Ty,
        base: Src,
        i: Src,
    },
}

pub struct Machine<'a> {
    m: &'a Module,
    /// Copies of the function programs without redundant work.
    ops: Vec<Vec<Ins>>,
    regs: Vec<u64>,
    /// The registers of each function that can call itself, and their values
    /// in the activations that wait for such a call.
    own: Vec<Vec<Reg>>,
    kept: Vec<u64>,
    memory: Memory,
    limits: Limits,
    input: &'a [u8],
    /// How far the operating system has handed out input, and how far the
    /// current stream has consumed it. Leaving a stream drops the difference.
    fed: usize,
    at: usize,
    /// The first argument's place in memory, and where each one ends.
    args: Vec<u64>,
    o: Outcome,
    /// What the entry function returned, if it did.
    result: Option<Vec<u64>>,
}

/// Where growing memory begins. Smaller addresses are data and storage.
const HIGH: u64 = 1 << 46;

/// Constant data followed by zero-initialized storage, and the used part of
/// each region that grows.
struct Memory {
    fixed: Vec<u8>,
    areas: Vec<Area>,
    grown: Vec<Vec<Vec<u8>>>,
    left: u64,
    full: bool,
}
impl Memory {
    /// The region behind an address, and the position inside it.
    fn place(&self, at: u64) -> (usize, usize, usize) {
        let at = at - HIGH;
        let k = self.areas.partition_point(|a| a.start <= at) - 1;
        let a = &self.areas[k];
        let i = (at - a.start) >> a.shift;
        (k, i as usize, (at - a.start - (i << a.shift)) as usize)
    }
    #[inline(always)]
    fn bytes(&self, at: u64, n: usize) -> &[u8] {
        if at < HIGH {
            return &self.fixed[at as usize..][..n];
        }
        self.high(at, n)
    }
    /// Memory that nobody wrote to is not read either, except for nothing.
    fn high(&self, at: u64, n: usize) -> &[u8] {
        if n == 0 {
            return &[];
        }
        let (k, i, from) = self.place(at);
        &self.grown[k][i][from..from + n]
    }
    /// Nothing when this much memory is more than the limit allows.
    #[inline(always)]
    fn space(&mut self, at: u64, n: usize) -> &mut [u8] {
        if at < HIGH {
            return &mut self.fixed[at as usize..][..n];
        }
        self.grow(at, n)
    }
    fn grow(&mut self, at: u64, n: usize) -> &mut [u8] {
        if n == 0 {
            return &mut [];
        }
        let (k, i, from) = self.place(at);
        let list = &mut self.grown[k];
        if list.len() <= i {
            list.resize_with(i + 1, Vec::new);
        }
        let data = &mut list[i];
        if data.len() < from + n {
            // The end of a struct can be padding, which copies read.
            let end = (from + n).next_multiple_of(8);
            let more = (end - data.len()) as u64;
            if more > self.left {
                self.full = true;
                return &mut [];
            }
            self.left -= more;
            data.resize(end, 0);
        }
        &mut data[from..from + n]
    }
    fn put(&mut self, at: u64, bytes: &[u8]) {
        let to = self.space(at, bytes.len());
        if to.len() == bytes.len() {
            to.copy_from_slice(bytes);
        }
    }
    fn copy(&mut self, from: u64, n: usize, to: u64) {
        if from.max(to) < HIGH {
            let from = from as usize;
            self.fixed.copy_within(from..from + n, to as usize);
        } else {
            let bytes = self.bytes(from, n).to_vec();
            self.put(to, &bytes);
        }
    }
}

pub fn run(m: &Module, entry: u32, input: &[u8], args: &[String], limits: &Limits) -> Outcome {
    match Machine::new(m, input, args, limits) {
        Some(mut vm) => {
            vm.o.end = vm.go(entry, limits.fuel);
            vm.o
        }
        None => Outcome::default(),
    }
}

const SPACE_BITS: u64 = 1 << b' ' | 1 << b'\t' | 1 << b'\r' | 1 << b'\n';

#[inline(always)]
fn space(c: u8) -> bool {
    c < 33 && SPACE_BITS >> c & 1 != 0
}

impl<'a> Machine<'a> {
    /// `None` when the program needs more storage than allowed.
    pub fn new(m: &'a Module, input: &'a [u8], args: &[String], limits: &Limits) -> Option<Self> {
        if m.storage > limits.storage || !valid(m) {
            return None;
        }
        // Zeroed pages come straight from the system and cost nothing until used.
        let mut memory = vec![0; m.data.len() + m.storage as usize];
        memory[..m.data.len()].copy_from_slice(&m.data);
        if !m.areas.is_empty() {
            memory[m.data.len()..][..8].copy_from_slice(&HIGH.to_le_bytes());
        }
        let prepared: Vec<_> = m
            .funcs
            .iter()
            .map(|f| {
                let n = m.regs.len();
                prune(copies(prepare(&f.ops, n), n))
            })
            .collect();
        let own = m
            .funcs
            .iter()
            .zip(&prepared)
            .map(|(f, ops)| registers(f, ops))
            .collect();
        let ops = prepared.into_iter().map(compile).collect();
        let mut places = Vec::new();
        if !args.is_empty() {
            places.push(memory.len() as u64);
            for a in args {
                memory.extend_from_slice(a.as_bytes());
                places.push(memory.len() as u64);
            }
        }
        Some(Self {
            m,
            ops,
            regs: vec![0; m.regs.len()],
            own,
            kept: Vec::new(),
            memory: Memory {
                fixed: memory,
                areas: m.areas.clone(),
                grown: vec![Vec::new(); m.areas.len()],
                left: u64::from(limits.storage - m.storage),
                full: false,
            },
            limits: *limits,
            input,
            fed: 0,
            at: 0,
            args: places,
            o: Outcome::default(),
            result: None,
        })
    }

    /// Call one function with values for its parameters. Functions clear
    /// their own buffers, so calls do not influence each other.
    pub fn call(&mut self, f: u32, args: &[u64], fuel: u64) -> (End, u64) {
        // The count of active calls, if there is one, starts at zero.
        let args = args.iter().copied().chain([0]);
        for (p, v) in self.m.funcs[f as usize].params.iter().zip(args) {
            self.regs[*p as usize] = v;
        }
        self.kept.clear();
        self.o.err.clear();
        let end = self.go(f, fuel);
        (end, self.o.steps)
    }
    /// The values of the last call, or the code of the trap that ended it.
    pub fn results(&self) -> std::result::Result<&[u64], String> {
        self.result.as_deref().ok_or_else(|| {
            let text = String::from_utf8_lossy(&self.o.err);
            let code = text.split(['@', '\n']).next().unwrap_or_default();
            if code.is_empty() { "exit" } else { code }.to_owned()
        })
    }

    #[inline(always)]
    fn reg(&self, r: Reg) -> u64 {
        // Machine::new checked every register index of the module.
        unsafe { *self.regs.get_unchecked(r as usize) }
    }
    #[inline(always)]
    fn set(&mut self, r: Reg, v: u64) {
        unsafe { *self.regs.get_unchecked_mut(r as usize) = v }
    }
    #[inline(always)]
    fn get(&self, s: Src) -> u64 {
        match s {
            Src::R(r) => self.reg(r),
            Src::K(k) => k,
        }
    }
    #[inline(always)]
    fn load(&self, ty: Ty, base: u64, i: u64) -> u64 {
        macro_rules! load {
            ($t:ty) => {{
                let at = base + i * size_of::<$t>() as u64;
                let bytes = self.memory.bytes(at, size_of::<$t>());
                <$t>::from_le_bytes(bytes.try_into().unwrap())
            }};
        }
        match ty {
            Ty::U(16) => load!(u16).into(),
            Ty::U(32) | Ty::F(32) => load!(u32).into(),
            Ty::I(8) => load!(i8) as u64,
            Ty::I(16) => load!(i16) as u64,
            Ty::I(32) => load!(i32) as u64,
            Ty::U(64) | Ty::I(64) | Ty::F(_) => load!(u64),
            _ => self.memory.bytes(base + i, 1)[0].into(),
        }
    }
    #[inline(always)]
    fn read(&self, ty: Ty, at: u64) -> u64 {
        macro_rules! load {
            ($t:ty) => {{
                let bytes = self.memory.bytes(at, size_of::<$t>());
                <$t>::from_le_bytes(bytes.try_into().unwrap())
            }};
        }
        match ty {
            Ty::U(16) => load!(u16).into(),
            Ty::U(32) | Ty::F(32) => load!(u32).into(),
            Ty::I(8) => load!(i8) as u64,
            Ty::I(16) => load!(i16) as u64,
            Ty::I(32) => load!(i32) as u64,
            Ty::U(64) | Ty::I(64) | Ty::F(_) => load!(u64),
            _ => self.memory.bytes(at, 1)[0].into(),
        }
    }
    fn trap(&mut self, text: &str) -> End {
        self.o.err.extend_from_slice(text.as_bytes());
        self.o.err.push(b'\n');
        End::Exit(101)
    }

    fn go(&mut self, entry: u32, fuel: u64) -> End {
        let m = self.m;
        if m.funcs[entry as usize].ops.is_empty() {
            return self.trap("empty@0");
        }
        let ops_all = std::mem::take(&mut self.ops);
        let mut stack: Vec<(usize, usize, &[Reg])> = Vec::new();
        let mut here = entry as usize;
        let mut ops: &[Ins] = &ops_all[entry as usize];
        let mut pc = 0;
        let mut left = fuel;
        self.result = None;
        let end = loop {
            if left == 0 {
                break End::Fuel;
            }
            left -= 1;
            let op = unsafe { ops.get_unchecked(pc) };
            pc += 1;
            match op {
                Ins::Set { d, s } => self.set(*d, self.get(*s)),
                Ins::Bin { op, ty, d, a, b } => {
                    let (a, b) = (self.get(*a), self.get(*b));
                    let v = match fast_bin(*op, *ty, a, b) {
                        Some(v) => v,
                        None => bin(*op, *ty, a, b),
                    };
                    self.set(*d, v);
                }

                Ins::Branch {
                    op,
                    ty,
                    a,
                    b,
                    when,
                    to,
                } => {
                    let (a, b) = (self.get(*a), self.get(*b));
                    let truth = match cmp(*op, *ty, a, b) {
                        Some(v) => v,
                        None => bin(*op, *ty, a, b) != 0,
                    };
                    if truth == *when {
                        pc = *to as usize;
                    }
                }
                Ins::Guard { op, ty, a, b, trap } => {
                    let (x, y) = (self.get(*a), self.get(*b));
                    let truth = match cmp(*op, *ty, x, y) {
                        Some(v) => v,
                        None => bin(*op, *ty, x, y) != 0,
                    };
                    if !truth {
                        break self.trap(&m.traps[*trap as usize]);
                    }
                }
                Ins::Load { ty, d, base, i } => {
                    let v = self.load(*ty, self.get(*base), self.get(*i));
                    self.set(*d, v);
                }
                Ins::Store { ty, base, i, v } => {
                    let n = size(*ty) as usize;
                    let at = self.get(*base) + self.get(*i) * n as u64;
                    let v = self.get(*v);
                    if at < HIGH {
                        let f = &mut self.memory.fixed;
                        let at = at as usize;
                        match n {
                            1 => f[at] = v as u8,
                            2 => f[at..at + 2].copy_from_slice(&(v as u16).to_le_bytes()),
                            4 => f[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes()),
                            8 => f[at..at + 8].copy_from_slice(&v.to_le_bytes()),
                            _ => {
                                let bytes = v.to_le_bytes();
                                f[at..at + n].copy_from_slice(&bytes[..n]);
                            }
                        }
                    } else {
                        let bytes = v.to_le_bytes();
                        self.memory.put(at, &bytes[..n]);
                        if self.memory.full {
                            break End::Storage;
                        }
                    }
                }
                Ins::Jump { to } => pc = *to as usize,
                Ins::Un { op, ty, d, a } => self.set(*d, un(*op, *ty, self.get(*a))),
                Ins::Cast { from, to, d, a } => {
                    self.set(*d, cast(*from, *to, self.get(*a)));
                }
                Ins::Addr { d, at, data } => {
                    let base = if *data { 0 } else { m.data.len() as u64 };
                    self.set(*d, base + u64::from(*at));
                }
                Ins::Call { f, args, d } => {
                    let to = *f as usize;
                    let f = &m.funcs[to];
                    if f.group != 0 && f.group == m.funcs[here].group {
                        // The arguments can be registers that the call reuses.
                        let values: Vec<_> = args.iter().map(|a| self.get(*a)).collect();
                        let own = &self.own[here];
                        let (regs, kept) = (&self.regs, &mut self.kept);
                        kept.extend(own.iter().map(|r| regs[*r as usize]));
                        if kept.len() as u64 * 8 > self.memory.left {
                            break End::Storage;
                        }
                        for (p, v) in f.params.iter().zip(values) {
                            self.set(*p, v);
                        }
                    } else {
                        for (p, a) in f.params.iter().zip(args.iter()) {
                            self.set(*p, self.get(*a));
                        }
                    }
                    stack.push((here, pc, d));
                    (here, ops, pc) = (to, &ops_all[to], 0);
                }
                Ins::Ret { v } => {
                    let Some((to, at, d)) = stack.pop() else {
                        let v: Vec<_> = v.iter().map(|v| self.get(*v)).collect();
                        let status = v.first().map_or(0, |v| *v as i32);
                        self.result = Some(v);
                        break End::Exit(status);
                    };
                    let f = &m.funcs[to];
                    if f.group != 0 && f.group == m.funcs[here].group {
                        let values: Vec<_> = v.iter().map(|v| self.get(*v)).collect();
                        let from = self.kept.len() - self.own[to].len();
                        let own = &self.own[to];
                        let regs = &mut self.regs;
                        for (r, v) in own.iter().zip(self.kept.drain(from..)) {
                            unsafe { *regs.get_unchecked_mut(*r as usize) = v };
                        }
                        for (d, v) in d.iter().zip(values) {
                            self.set(*d, v);
                        }
                    } else {
                        for (d, v) in d.iter().zip(v.iter()) {
                            self.set(*d, self.get(*v));
                        }
                    }
                    (here, ops, pc) = (to, &ops_all[to], at);
                }
                Ins::Trap { trap } => break self.trap(&m.traps[*trap as usize]),
                Ins::Exit { v } => break End::Exit(self.get(*v) as i32),
                Ins::BinBranch {
                    bop,
                    bty,
                    d,
                    ba,
                    bb,
                    op,
                    ty,
                    a,
                    b,
                    when,
                    to,
                } => {
                    let (x, y) = (self.get(*ba), self.get(*bb));
                    let v = match fast_bin(*bop, *bty, x, y) {
                        Some(v) => v,
                        None => bin(*bop, *bty, x, y),
                    };
                    self.set(*d, v);
                    let (x, y) = (self.get(*a), self.get(*b));
                    let truth = match cmp(*op, *ty, x, y) {
                        Some(v) => v,
                        None => bin(*op, *ty, x, y) != 0,
                    };
                    if truth == *when {
                        pc = *to as usize;
                    }
                }
                Ins::BinGuard {
                    bop,
                    bty,
                    d,
                    ba,
                    bb,
                    op,
                    ty,
                    a,
                    b,
                    trap,
                } => {
                    let (x, y) = (self.get(*ba), self.get(*bb));
                    let v = match fast_bin(*bop, *bty, x, y) {
                        Some(v) => v,
                        None => bin(*bop, *bty, x, y),
                    };
                    self.set(*d, v);
                    let (x, y) = (self.get(*a), self.get(*b));
                    let truth = match cmp(*op, *ty, x, y) {
                        Some(v) => v,
                        None => bin(*op, *ty, x, y) != 0,
                    };
                    if !truth {
                        break self.trap(&m.traps[*trap as usize]);
                    }
                }
                Ins::BinStore {
                    bop,
                    bty,
                    d,
                    ba,
                    bb,
                    ty,
                    base,
                    i,
                } => {
                    let (x, y) = (self.get(*ba), self.get(*bb));
                    let v = match fast_bin(*bop, *bty, x, y) {
                        Some(v) => v,
                        None => bin(*bop, *bty, x, y),
                    };
                    self.set(*d, v);
                    let n = size(*ty) as usize;
                    let at = self.get(*base) + self.get(*i) * n as u64;
                    if at < HIGH {
                        let f = &mut self.memory.fixed;
                        let at = at as usize;
                        match n {
                            1 => f[at] = v as u8,
                            2 => f[at..at + 2].copy_from_slice(&(v as u16).to_le_bytes()),
                            4 => f[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes()),
                            8 => f[at..at + 8].copy_from_slice(&v.to_le_bytes()),
                            _ => {
                                let bytes = v.to_le_bytes();
                                f[at..at + n].copy_from_slice(&bytes[..n]);
                            }
                        }
                    } else {
                        let bytes = v.to_le_bytes();
                        self.memory.put(at, &bytes[..n]);
                        if self.memory.full {
                            break End::Storage;
                        }
                    }
                }
                Ins::CastStore {
                    from,
                    to,
                    d,
                    a,
                    ty,
                    base,
                    i,
                } => {
                    let v = cast(*from, *to, self.get(*a));
                    self.set(*d, v);
                    let n = size(*ty) as usize;
                    let at = self.get(*base) + self.get(*i) * n as u64;
                    if at < HIGH {
                        let f = &mut self.memory.fixed;
                        let at = at as usize;
                        match n {
                            1 => f[at] = v as u8,
                            2 => f[at..at + 2].copy_from_slice(&(v as u16).to_le_bytes()),
                            4 => f[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes()),
                            8 => f[at..at + 8].copy_from_slice(&v.to_le_bytes()),
                            _ => {
                                let bytes = v.to_le_bytes();
                                f[at..at + n].copy_from_slice(&bytes[..n]);
                            }
                        }
                    } else {
                        let bytes = v.to_le_bytes();
                        self.memory.put(at, &bytes[..n]);
                        if self.memory.full {
                            break End::Storage;
                        }
                    }
                }
                // Stop speculative evaluation before entering a native service.
                Ins::Host {
                    h: Host::Sys(_), ..
                } => break End::Fuel,
                Ins::Host {
                    h: Host::Native(k), ..
                } => break End::Native(*k),
                Ins::Host { h, args, d } => {
                    let mut a = [0; 4];
                    for (x, s) in a.iter_mut().zip(args.iter()) {
                        *x = self.get(*s);
                    }
                    let (work, r) = self.host(*h, a);
                    left = left.saturating_sub(work);
                    for (d, v) in d.iter().zip(r) {
                        self.set(*d, v);
                    }
                    if self.o.out.len() + self.o.err.len() > self.limits.output {
                        break End::Output;
                    }
                    if self.memory.full {
                        break End::Storage;
                    }
                }
            }
        };
        self.o.steps = fuel - left;
        self.ops = ops_all;
        end
    }

    fn put(&mut self, fd: u64, bytes: &[u8]) {
        let out = if fd == 1 {
            &mut self.o.out
        } else {
            &mut self.o.err
        };
        // One byte past the limit is enough to stop the program.
        let n = bytes.len().min(self.limits.output + 1);
        out.extend_from_slice(&bytes[..n]);
    }

    fn item(&mut self, fd: u64, mut text: String, last: u64) {
        if last != 0 {
            text.push('\n');
        }
        self.put(fd, text.as_bytes());
    }

    /// Returns the work done, in steps, and up to three results.
    fn host(&mut self, h: Host, a: [u64; 4]) -> (u64, [u64; 3]) {
        let mut r = [0; 3];
        let mut work = 0;
        match h {
            Host::Write | Host::PutS => {
                let n = a[2].min(self.limits.output as u64 + 1);
                work = n / 16;
                let bytes = self.memory.bytes(a[1], n as usize);
                let out = if a[0] == 1 {
                    &mut self.o.out
                } else {
                    &mut self.o.err
                };
                out.extend_from_slice(bytes);
                if h == Host::PutS && a[3] != 0 {
                    self.put(a[0], b"\n");
                }
            }
            Host::PutU => {
                let (fd, mut v, last) = (a[0], a[1], a[2]);
                let mut b = [0u8; 21];
                let mut i = 20;
                loop {
                    i -= 1;
                    b[i] = b'0' + (v % 10) as u8;
                    v /= 10;
                    if v == 0 {
                        break;
                    }
                }
                if last != 0 {
                    b[20] = b'\n';
                }
                self.put(fd, &b[i..20 + usize::from(last != 0)]);
            }
            Host::PutI => {
                let (fd, mut v, last) = (a[0], (a[1] as i64).unsigned_abs(), a[2]);
                let mut b = [0u8; 21];
                let mut i = 20;
                loop {
                    i -= 1;
                    b[i] = b'0' + (v % 10) as u8;
                    v /= 10;
                    if v == 0 {
                        break;
                    }
                }
                if (a[1] as i64) < 0 {
                    i -= 1;
                    b[i] = b'-';
                }
                if last != 0 {
                    b[20] = b'\n';
                }
                self.put(fd, &b[i..20 + usize::from(last != 0)]);
            }
            Host::PutB => {
                let (fd, last) = (a[0], a[2]);
                let word: &[u8] = if a[1] != 0 { b"true" } else { b"false" };
                let mut b = [0u8; 6];
                let end = word.len() + usize::from(last != 0);
                b[..word.len()].copy_from_slice(word);
                if last != 0 {
                    b[word.len()] = b'\n';
                }
                self.put(fd, &b[..end]);
            }
            Host::PutF(ty) => self.item(a[0], show_float(ty, a[1]), a[2]),
            Host::PutFixed => {
                self.item(a[0], show_fixed(f64::from_bits(a[1]), a[2] as usize), a[3]);
            }
            Host::Read => {
                self.o.read = true;
                let n = (self.input.len() - self.fed).min(a[1] as usize);
                self.memory.put(a[0], &self.input[self.fed..self.fed + n]);
                self.fed += n;
                work = n as u64 / 16;
                r[0] = n as u64;
            }
            Host::Digits(_) | Host::Line | Host::Word => {
                self.o.read = true;
                // A zeroed state marks the first call of a stream.
                if self.read(Ty::U(8), a[0]) == 0 {
                    self.memory.put(a[0], &[1]);
                    self.at = self.fed;
                }
                let before = self.at;
                if let Host::Digits(checked) = h {
                    let [status, v] = self.digits(checked, a[2] as usize);
                    (r[0], r[1]) = (status, v);
                } else {
                    let (status, from, n) =
                        self.text_item(h == Host::Line, a[2] as usize, a[3] as usize);
                    self.memory.put(a[1], &self.input[from..from + n]);
                    r = [status, a[1], n as u64];
                }
                work = (self.at - before) as u64 / 4;
            }
            Host::Parse(ty) => {
                let [code, bits] = parse_text(ty, self.memory.bytes(a[0], a[1] as usize));
                (r[0], r[1]) = (code, bits);
                work = a[1];
            }
            Host::Sort(ty) => {
                let n = size(ty);
                if !self.sort_int(ty, a[0], a[1] as usize) {
                    let mut items = Vec::with_capacity(a[1] as usize);
                    for i in 0..a[1] {
                        let v = self.read(ty, a[0] + i * n);
                        items.push((sort_key(ty, v), v));
                    }
                    arrange(&mut items);
                    for (i, (_, v)) in items.iter().enumerate() {
                        let v = &v.to_le_bytes()[..n as usize];
                        self.memory.put(a[0] + i as u64 * n, v);
                    }
                }
                work = a[1] * 8;
            }
            Host::ArgCount => r[0] = (self.args.len() as u64).saturating_sub(1),
            Host::Arg => {
                let i = a[0] as usize;
                r[0] = self.args[i];
                r[1] = self.args[i + 1] - r[0];
            }
            Host::Count8 | Host::Find8 => {
                let bytes = self.memory.bytes(a[0], a[1] as usize);
                work = a[1] / 16;
                r[0] = if h == Host::Count8 {
                    count_eq(bytes, a[2] as u8)
                } else {
                    memchr::memchr(a[2] as u8, bytes).map_or(a[1], |i| i as u64)
                };
            }
            Host::Sum8 => {
                work = a[1] / 16;
                r[0] = sum_bytes(self.memory.bytes(a[0], a[1] as usize));
            }
            Host::Zero => {
                work = a[1] / 16;
                self.memory.space(a[0], a[1] as usize).fill(0);
            }
            Host::Copy => {
                work = a[1] / 16;
                self.memory.copy(a[0], a[1] as usize, a[2]);
            }
            Host::Equal | Host::Less => {
                work = a[1] / 16;
                let [x, y] =
                    [(a[0], a[1]), (a[2], a[3])].map(|(at, n)| self.memory.bytes(at, n as usize));
                r[0] = if h == Host::Less { x < y } else { x == y }.into();
            }
            Host::Dict => {
                self.memory
                    .space(a[0], 32 + 4 * (1 + a[3] as usize))
                    .fill(0);
                for (i, v) in a[1..].iter().enumerate() {
                    self.memory.put(a[0] + 8 * (i as u64 + 1), &v.to_le_bytes());
                }
                work = a[3] / 2;
            }
            Host::Table => {
                let first = [0, MARK, 0, FIRST].map(u64::to_le_bytes);
                self.memory.put(a[0], first.as_flattened());
                self.memory.space(a[0] + 32, 64).fill(0);
            }
            Host::Show(Ty::Bool) => {
                let word: &[u8] = if a[1] != 0 { b"true" } else { b"false" };
                self.memory.put(a[0], word);
                (work, r[0]) = (2, word.len() as u64);
            }
            Host::Show(Ty::I(_)) => {
                let mut b = [0u8; 21];
                let v = a[1] as i64;
                let (from, len) = if v < 0 {
                    let (i, n) = digits(v.unsigned_abs(), &mut b);
                    b[i - 1] = b'-';
                    (i - 1, n + 1)
                } else {
                    digits(v as u64, &mut b)
                };
                self.memory.put(a[0], &b[from..from + len]);
                (work, r[0]) = (2, len as u64);
            }
            Host::Show(ty) if ty.float() => {
                let text = show_float(ty, a[1]);
                self.memory.put(a[0], text.as_bytes());
                (work, r[0]) = (2, text.len() as u64);
            }
            Host::Show(_) => {
                let mut b = [0u8; 21];
                let (from, len) = digits(a[1], &mut b);
                self.memory.put(a[0], &b[from..from + len]);
                (work, r[0]) = (2, len as u64);
            }
            Host::ShowFixed => {
                let text = show_fixed(f64::from_bits(a[1]), a[2] as usize);
                self.memory.put(a[0], text.as_bytes());
                (work, r[0]) = (2, text.len() as u64);
            }
            Host::Slot | Host::SlotAny => {
                work = 4 + a[2] / 8;
                r[0] = self.slot(a[0], (a[1], a[2]), a[3] != 0);
            }
            Host::Key | Host::KeyAny => {
                (r[0], r[1]) = self.key(a[0], a[1]);
            }
            Host::Cut => {
                let text = self.memory.bytes(a[0], a[1] as usize);
                let (start, size) = cut(text, a[2], a[3]);
                work = (start + size) as u64 / 16;
                (r[0], r[1]) = (a[0] + start as u64, size as u64);
            }
            Host::Utf8 => {
                work = a[1] / 16;
                r[0] = std::str::from_utf8(self.memory.bytes(a[0], a[1] as usize))
                    .map_or(u64::MAX, |s| s.chars().count() as u64);
            }
            Host::Hex => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                let n = a[1].min(self.limits.output as u64) as usize;
                let mut text = Vec::with_capacity(2 * n + 1);
                for &b in self.memory.bytes(a[0], n) {
                    text.push(HEX[usize::from(b >> 4)]);
                    text.push(HEX[usize::from(b & 15)]);
                }
                text.push(b'\n');
                work = a[1];
                self.put(1, &text);
            }
            Host::Sys(_) | Host::Native(_) => unreachable!(),
            Host::Flush | Host::Parts(_) => {}
            Host::Vector(_) => unreachable!("native loop kernel"),
        }
        (work, r)
    }

    /// Sort integer scalars in place with a stable radix sort. Returns false
    /// for other types, which take the general path.
    fn sort_int(&mut self, ty: Ty, at: u64, len: usize) -> bool {
        let (n, signed, pass) = match ty {
            Ty::Bool | Ty::U(8) => (1usize, false, 1u8),
            Ty::I(8) => (1, true, 1),
            Ty::U(16) => (2, false, 2),
            Ty::I(16) => (2, true, 2),
            Ty::U(32) => (4, false, 4),
            Ty::I(32) => (4, true, 4),
            Ty::U(64) => (8, false, 8),
            Ty::I(64) => (8, true, 8),
            _ => return false,
        };
        if len == 0 {
            return true;
        }
        if matches!(ty, Ty::U(32) | Ty::I(32)) && at < HIGH {
            return if ty == Ty::I(32) {
                self.sort_fixed_u32::<true>(at, len)
            } else {
                self.sort_fixed_u32::<false>(at, len)
            };
        }
        if matches!(ty, Ty::U(64) | Ty::I(64)) && at < HIGH {
            return if ty == Ty::I(64) {
                self.sort_fixed_u64::<true>(at, len)
            } else {
                self.sort_fixed_u64::<false>(at, len)
            };
        }
        let sign = if n <= 4 { 1u32 << (n * 8 - 1) } else { 0 };
        if at >= HIGH {
            if n <= 4 {
                let mask = if n == 4 {
                    u32::MAX
                } else {
                    (1u32 << (n * 8)) - 1
                };
                let mut v: Vec<u32> = (0..len)
                    .map(|i| {
                        let x = self.read(ty, at + i as u64 * n as u64) as u32 & mask;
                        if signed { x ^ sign } else { x }
                    })
                    .collect();
                radix_u32(&mut v, pass);
                for (i, &x) in v.iter().enumerate() {
                    let x = if signed { x ^ sign } else { x };
                    self.memory
                        .put(at + i as u64 * n as u64, &x.to_le_bytes()[..n]);
                }
            } else {
                let mut v: Vec<u64> = (0..len)
                    .map(|i| {
                        let x = self.read(ty, at + i as u64 * n as u64);
                        if signed { x ^ (1 << 63) } else { x }
                    })
                    .collect();
                radix_u64(&mut v, pass);
                for (i, &x) in v.iter().enumerate() {
                    let x = if signed { x ^ (1 << 63) } else { x };
                    self.memory.put(at + i as u64 * n as u64, &x.to_le_bytes());
                }
            }
            return true;
        }
        let start = at as usize;
        let bytes = len * n;
        let data = &mut self.memory.fixed[start..start + bytes];
        if n <= 4 {
            let mut v: Vec<u32> = data
                .chunks_exact(n)
                .map(|c| {
                    let x = c.iter().rev().fold(0u32, |x, b| x << 8 | u32::from(*b));
                    if signed { x ^ sign } else { x }
                })
                .collect();
            radix_u32(&mut v, pass);
            for (out, x) in data.chunks_exact_mut(n).zip(v) {
                let x = if signed { x ^ sign } else { x };
                out.copy_from_slice(&x.to_le_bytes()[..n]);
            }
        } else {
            let mut v: Vec<u64> = data
                .as_chunks::<8>()
                .0
                .iter()
                .map(|c| {
                    let x = u64::from_le_bytes(*c);
                    if signed { x ^ (1 << 63) } else { x }
                })
                .collect();
            radix_u64(&mut v, pass);
            for (out, x) in data.as_chunks_mut::<8>().0.iter_mut().zip(v) {
                let x = if signed { x ^ (1 << 63) } else { x };
                *out = x.to_le_bytes();
            }
        }
        true
    }

    /// Sort 32-bit elements in place without copying them out of fixed memory.
    fn sort_fixed_u32<const S: bool>(&mut self, at: u64, len: usize) -> bool {
        if len < 2 {
            return true;
        }
        const SIGN: u32 = 1 << 31;
        let start = at as usize;
        let data = &mut self.memory.fixed[start..start + len * 4];
        let mut tmp = vec![0u32; len];
        for pass in 0..4 {
            let shift = pass * 8;
            let mut count = [0usize; 256];
            if pass % 2 == 0 {
                for c in data.as_chunks::<4>().0 {
                    let mut x = u32::from_le_bytes(*c);
                    if S && pass == 0 {
                        x ^= SIGN;
                    }
                    count[((x >> shift) & 255) as usize] += 1;
                }
            } else {
                for &x in tmp.iter() {
                    count[((x >> shift) & 255) as usize] += 1;
                }
            }
            let mut sum = 0;
            for c in &mut count {
                let k = *c;
                *c = sum;
                sum += k;
            }
            if pass % 2 == 0 {
                for c in data.as_chunks::<4>().0 {
                    let mut x = u32::from_le_bytes(*c);
                    if S && pass == 0 {
                        x ^= SIGN;
                    }
                    let k = ((x >> shift) & 255) as usize;
                    tmp[count[k]] = x;
                    count[k] += 1;
                }
            } else {
                for &x in tmp.iter() {
                    let k = ((x >> shift) & 255) as usize;
                    let p = count[k];
                    let x = if S && pass == 3 { x ^ SIGN } else { x };
                    data[p * 4..p * 4 + 4].copy_from_slice(&x.to_le_bytes());
                    count[k] += 1;
                }
            }
        }
        true
    }

    /// Sort 64-bit elements in place without copying them out of fixed memory.
    fn sort_fixed_u64<const S: bool>(&mut self, at: u64, len: usize) -> bool {
        if len < 2 {
            return true;
        }
        const SIGN: u64 = 1 << 63;
        let start = at as usize;
        let data = &mut self.memory.fixed[start..start + len * 8];
        let mut tmp = vec![0u64; len];
        for pass in 0..8 {
            let shift = pass * 8;
            let mut count = [0usize; 256];
            if pass % 2 == 0 {
                for c in data.as_chunks::<8>().0 {
                    let mut x = u64::from_le_bytes(*c);
                    if S && pass == 0 {
                        x ^= SIGN;
                    }
                    count[((x >> shift) & 255) as usize] += 1;
                }
            } else {
                for &x in tmp.iter() {
                    count[((x >> shift) & 255) as usize] += 1;
                }
            }
            let mut sum = 0;
            for c in &mut count {
                let k = *c;
                *c = sum;
                sum += k;
            }
            if pass % 2 == 0 {
                for c in data.as_chunks::<8>().0 {
                    let mut x = u64::from_le_bytes(*c);
                    if S && pass == 0 {
                        x ^= SIGN;
                    }
                    let k = ((x >> shift) & 255) as usize;
                    tmp[count[k]] = x;
                    count[k] += 1;
                }
            } else {
                for &x in tmp.iter() {
                    let k = ((x >> shift) & 255) as usize;
                    let p = count[k];
                    let x = if S && pass == 7 { x ^ SIGN } else { x };
                    data[p * 8..p * 8 + 8].copy_from_slice(&x.to_le_bytes());
                    count[k] += 1;
                }
            }
        }
        true
    }

    /// Address and length of one key in the layout of `dict.c`.
    fn key(&self, at: u64, i: u64) -> (u64, u64) {
        let (ends, bytes) = self.parts(at);
        let end = |i| self.read(Ty::U(32), ends + 4 * i);
        let from = if i > 0 { end(i - 1) } else { 0 };
        (bytes + from, end(i) - from)
    }
    /// Where a dict keeps the end of each key, and the keys.
    fn parts(&self, at: u64) -> (u64, u64) {
        let word = |k: u64| self.read(U64, at + 8 * k);
        if word(1) == MARK {
            return (at + ENDS, at + ENDS + 4 * KEYS);
        }
        let ends = at + 32 + 4 * (word(3) + 1);
        (ends, ends + 4 * word(1))
    }
    /// Double the index of a dict that grows.
    fn widen(&mut self, at: u64, mask: u64) {
        self.memory.put(at + 24, &mask.to_le_bytes());
        let mut index = vec![0u32; mask as usize + 1];
        let n = self.read(U64, at);
        let (ends, bytes) = (at + ENDS, at + ENDS + 4 * KEYS);
        let mut from = 0u64;
        for i in 0..n {
            let end = self.read(Ty::U(32), ends + 4 * i);
            let key = self.memory.bytes(bytes + from, (end - from) as usize);
            let h = key_hash(key);
            let tag = (h >> 32) as u32 & !(mask as u32);
            let mut k = h & mask;
            while index[k as usize] != 0 {
                k = (k + 1) & mask;
            }
            index[k as usize] = tag | (i as u32 + 1);
            from = end;
        }
        let bytes: Vec<_> = index.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.memory.put(at + 32, &bytes);
    }
    fn slot(&mut self, at: u64, key: (u64, u64), add: bool) -> u64 {
        let len = self.read(U64, at);
        let cap = self.read(U64, at + 8);
        let room = self.read(U64, at + 16);
        let mask = self.read(U64, at + 24);
        let grows = cap == MARK;
        let (cap, room, ends, bytes) = if grows {
            (KEYS, ROOM, at + ENDS, at + ENDS + 4 * KEYS)
        } else {
            let ends = at + 32 + 4 * (mask + 1);
            (cap, room, ends, ends + 4 * cap)
        };
        let h = key_hash(self.memory.bytes(key.0, key.1 as usize));
        let tag = (h >> 32) as u32 & !(mask as u32);
        let mut i = h & mask;
        loop {
            let entry = self.read(Ty::U(32), at + 32 + 4 * i) as u32;
            if entry == 0 {
                if !add {
                    return len;
                }
                break;
            }
            if (entry ^ tag) & !(mask as u32) == 0 {
                let k = (entry & mask as u32) - 1;
                let from = if k > 0 {
                    self.read(Ty::U(32), ends + 4 * (u64::from(k) - 1))
                } else {
                    0
                };
                let end = self.read(Ty::U(32), ends + 4 * u64::from(k));
                let n = end - from;
                if n == key.1
                    && self.memory.bytes(bytes + from, n as usize)
                        == self.memory.bytes(key.0, key.1 as usize)
                {
                    return u64::from(k);
                }
            }
            i = (i + 1) & mask;
        }
        let used = if len == 0 {
            0
        } else {
            self.read(Ty::U(32), ends + 4 * (len - 1))
        };
        if len == cap || key.1 > room - used {
            return u64::MAX;
        }
        self.memory.copy(key.0, key.1 as usize, bytes + used);
        let end = (used + key.1) as u32;
        self.memory.put(ends + 4 * len, &end.to_le_bytes());
        let entry = tag | (len as u32 + 1);
        self.memory.put(at + 32 + 4 * i, &entry.to_le_bytes());
        self.memory.put(at, &(len + 1).to_le_bytes());
        if grows && 2 * len >= mask && !self.memory.full {
            self.widen(at, 2 * mask + 1);
        }
        len
    }

    /// Refill a stream buffer that still holds everything after `at`.
    fn refill(&mut self, room: usize) -> bool {
        let n = room.min(self.input.len() - self.fed);
        self.fed += n;
        n > 0
    }

    /// Status, position and length of the next line or word.
    fn text_item(&mut self, line: bool, cap: usize, limit: usize) -> (u64, usize, usize) {
        let input = self.input;
        let mut n = 0;
        loop {
            if !line && n == 0 {
                let mut at = self.at;
                while at < self.fed && space(input[at]) {
                    at += 1;
                }
                self.at = at;
            }
            let start = self.at;
            let end = self.fed;
            let mut i = start + n;
            if line {
                if end - i > 16 {
                    i = memchr::memchr(b'\n', &input[i..end]).map_or(end, |p| i + p);
                } else {
                    while i < end && input[i] != b'\n' {
                        i += 1;
                    }
                }
            } else {
                while i < end && !space(input[i]) {
                    i += 1;
                }
            }
            n = i - start;
            let more = n == end - start;
            let cr = line && n > 0 && input[start + n - 1] == b'\r';
            if n - usize::from(cr) > limit {
                return (2, 0, 0);
            }
            if more && self.refill((cap - n).min(65536)) {
                continue;
            }
            if more && n == 0 {
                return (0, 0, 0);
            }
            let from = self.at;
            self.at += n + usize::from(line && n < end - start);
            return (1, from, n - usize::from(cr));
        }
    }

    /// The whole input is present, so the scan itself needs no buffer.
    fn digits(&mut self, checked: Option<Ty>, cap: usize) -> [u64; 2] {
        let rest = &self.input[self.at..];
        let Some(skip) = rest.iter().position(|&c| !space(c)) else {
            self.at = self.input.len();
            self.fed = self.at;
            return [0, 0];
        };
        let rest = &rest[skip..];
        let n = rest.iter().position(|&c| space(c)).unwrap_or(rest.len());
        self.at += skip + n + usize::from(n < rest.len());
        while self.fed < self.at {
            self.refill(cap);
        }
        let negative = rest[0] == b'-' && matches!(checked, Some(Ty::I(_)));
        let text = &rest[usize::from(negative)..n];
        if text.is_empty() || !text.iter().all(u8::is_ascii_digit) {
            return [2, 0];
        }
        let Some(ty) = checked else {
            let v = text.iter().fold(0u64, |v, c| {
                v.wrapping_mul(10).wrapping_add(u64::from(c - b'0'))
            });
            return [1, v];
        };
        let mut v = 0i128;
        for c in text {
            v = v * 10 + i128::from(c - b'0');
            if v > 1 << 64 {
                return [2, 0];
            }
        }
        if negative {
            v = -v;
        }
        let bits = v as u64;
        let back = if matches!(ty, Ty::I(_)) {
            i128::from(bits as i64)
        } else {
            i128::from(bits)
        };
        [
            if back == v && extend(ty, bits) == bits {
                1
            } else {
                2
            },
            bits,
        ]
    }
}

/// Write the decimal digits of `v` at the end of `b`, returning start and length.
fn digits(mut v: u64, b: &mut [u8; 21]) -> (usize, usize) {
    let mut i = 20;
    loop {
        i -= 1;
        b[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    (i, 20 - i)
}

/// Count bytes equal to `needle` eight bytes at a time.
fn count_eq(bytes: &[u8], needle: u8) -> u64 {
    let pat = u64::from(needle) * 0x0101_0101_0101_0101;
    let (words, tail) = bytes.as_chunks::<8>();
    let mut n = 0;
    for &c in words {
        let x = u64::from_le_bytes(c) ^ pat;
        let low = (x & 0x7f7f_7f7f_7f7f_7f7f).wrapping_add(0x7f7f_7f7f_7f7f_7f7f);
        let zero =
            !((low & 0x8080_8080_8080_8080) | (x & 0x8080_8080_8080_8080)) & 0x8080_8080_8080_8080;
        n += u64::from((zero >> 7).count_ones());
    }
    n + tail.iter().filter(|&&b| b == needle).count() as u64
}

/// Sum bytes four at a time in sixteen-bit lanes.
fn sum_bytes(bytes: &[u8]) -> u64 {
    let (words, tail) = bytes.as_chunks::<8>();
    let mut n = 0u64;
    for &c in words {
        let x = u64::from_le_bytes(c);
        let y = (x & 0x00ff_00ff_00ff_00ff) + ((x >> 8) & 0x00ff_00ff_00ff_00ff);
        let y = (y & 0x0000_ffff_0000_ffff) + ((y >> 16) & 0x0000_ffff_0000_ffff);
        n = n.wrapping_add((y & 0xffff_ffff) + (y >> 32));
    }
    n + tail.iter().map(|b| u64::from(*b)).sum::<u64>()
}

fn radix_u32(v: &mut Vec<u32>, passes: u8) {
    let n = v.len();
    if n < 2 {
        return;
    }
    let mut tmp = vec![0u32; n];
    for pass in 0..passes {
        let shift = u32::from(pass) * 8;
        let mut count = [0usize; 256];
        for &x in v.iter() {
            count[((x >> shift) & 255) as usize] += 1;
        }
        let mut sum = 0;
        for c in &mut count {
            let k = *c;
            *c = sum;
            sum += k;
        }
        for &x in v.iter() {
            let k = ((x >> shift) & 255) as usize;
            tmp[count[k]] = x;
            count[k] += 1;
        }
        std::mem::swap(v, &mut tmp);
    }
}

fn radix_u64(v: &mut Vec<u64>, passes: u8) {
    let n = v.len();
    if n < 2 {
        return;
    }
    let mut tmp = vec![0u64; n];
    for pass in 0..passes {
        let shift = u32::from(pass) * 8;
        let mut count = [0usize; 256];
        for &x in v.iter() {
            count[((x >> shift) & 255) as usize] += 1;
        }
        let mut sum = 0;
        for c in &mut count {
            let k = *c;
            *c = sum;
            sum += k;
        }
        for &x in v.iter() {
            let k = ((x >> shift) & 255) as usize;
            tmp[count[k]] = x;
            count[k] += 1;
        }
        std::mem::swap(v, &mut tmp);
    }
}

#[inline(always)]
fn mix(h: u64, v: u64) -> u64 {
    let h = (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    h ^ (h >> 32)
}

/// The key hash of `dict.c`, which keeps short keys to a few loads.
fn key_hash(b: &[u8]) -> u64 {
    let mut h = b.len() as u64;
    let mut p = b;
    while p.len() > 16 {
        let w = u64::from_le_bytes(p[..8].try_into().unwrap());
        h = mix(h, w);
        p = &p[8..];
    }
    let n = p.len();
    if n >= 8 {
        let a = u64::from_le_bytes(p[..8].try_into().unwrap());
        let z = u64::from_le_bytes(p[n - 8..].try_into().unwrap());
        mix(mix(h, a), z)
    } else if n >= 4 {
        let a = u32::from_le_bytes(p[..4].try_into().unwrap());
        let z = u32::from_le_bytes(p[n - 4..].try_into().unwrap());
        mix(mix(h, u64::from(a)), u64::from(z))
    } else {
        if n > 0 {
            let v = u64::from(p[0]) | (u64::from(p[n >> 1]) << 8) | (u64::from(p[n - 1]) << 16);
            h = mix(h, v);
        }
        mix(h, 0)
    }
}

/// Where a word or a separated piece starts in a text, and its length.
fn cut(text: &[u8], separator: u64, index: u64) -> (usize, usize) {
    let words = separator == SPACES;
    let ends = |b: u8| match words {
        true => space(b),
        false => u64::from(b) == separator,
    };
    let (mut at, mut left) = (0, index);
    loop {
        while words && at < text.len() && ends(text[at]) {
            at += 1;
        }
        let size = text[at..].iter().take_while(|b| !ends(**b)).count();
        if left == 0 {
            return (at, size);
        }
        if at + size == text.len() {
            return (text.len(), 0);
        }
        (at, left) = (at + size + 1, left - 1);
    }
}

/// The common 64-bit integer operations without the type and float checks
/// of `bin`. Floats and narrower types go through `bin`.
#[inline(always)]
fn fast_bin(op: Bin, ty: Ty, a: u64, b: u64) -> Option<u64> {
    let signed = match ty {
        Ty::U(64) => false,
        Ty::I(64) => true,
        _ => return None,
    };
    let (x, y) = (a as i64, b as i64);
    Some(match op {
        Bin::Add => a.wrapping_add(b),
        Bin::Sub => a.wrapping_sub(b),
        Bin::Mul => a.wrapping_mul(b),
        Bin::Div => {
            if signed {
                x.checked_div(y).unwrap_or(0) as u64
            } else {
                a.checked_div(b).unwrap_or(0)
            }
        }
        Bin::Rem => {
            if signed {
                x.checked_rem(y).unwrap_or(0) as u64
            } else {
                a.checked_rem(b).unwrap_or(0)
            }
        }
        Bin::And => a & b,
        Bin::Or => a | b,
        Bin::Xor => a ^ b,
        Bin::Shl => a << (b & 63),
        Bin::Shr => {
            if signed {
                (x >> (b & 63)) as u64
            } else {
                a >> (b & 63)
            }
        }
        Bin::Min => {
            if (signed && x < y) || (!signed && a < b) {
                a
            } else {
                b
            }
        }
        Bin::Max => {
            if (signed && x < y) || (!signed && a < b) {
                b
            } else {
                a
            }
        }
        Bin::Eq => (a == b).into(),
        Bin::Ne => (a != b).into(),
        Bin::Lt => {
            if signed {
                (x < y).into()
            } else {
                (a < b).into()
            }
        }
        Bin::Le => {
            if signed {
                (x <= y).into()
            } else {
                (a <= b).into()
            }
        }
        Bin::Gt => {
            if signed {
                (x > y).into()
            } else {
                (a > b).into()
            }
        }
        Bin::Ge => {
            if signed {
                (x >= y).into()
            } else {
                (a >= b).into()
            }
        }
    })
}

/// Compare two integer registers. Floats need the special rules of `bin`.
#[inline(always)]
fn cmp(op: Bin, ty: Ty, a: u64, b: u64) -> Option<bool> {
    if ty.float() {
        return None;
    }
    let signed = matches!(ty, Ty::I(_));
    Some(match op {
        Bin::Eq => a == b,
        Bin::Ne => a != b,
        Bin::Lt => {
            if signed {
                (a as i64) < (b as i64)
            } else {
                a < b
            }
        }
        Bin::Le => {
            if signed {
                (a as i64) <= (b as i64)
            } else {
                a <= b
            }
        }
        Bin::Gt => {
            if signed {
                (a as i64) > (b as i64)
            } else {
                a > b
            }
        }
        Bin::Ge => {
            if signed {
                (a as i64) >= (b as i64)
            } else {
                a >= b
            }
        }
        _ => return None,
    })
}

/// Every register, function, trap and jump of the module is in range, and
/// execution cannot run past the end of a function. The loop below relies
/// on this for unchecked indexing.
fn valid(m: &Module) -> bool {
    let regs = m.regs.len();
    let r = |r: Reg| (r as usize) < regs;
    let s = |s: Src| match s {
        Src::R(r) => (r as usize) < regs,
        Src::K(_) => true,
    };
    m.funcs.iter().all(|f| {
        let n = f.ops.len();
        f.params.iter().copied().all(r)
            && (n == 0
                || (f.ops.iter().all(|op| match op {
                    Op::Set { d, s: a } => r(*d) && s(*a),
                    Op::Bin { d, a, b, .. } => r(*d) && s(*a) && s(*b),
                    Op::Un { d, a, .. } | Op::Cast { d, a, .. } => r(*d) && s(*a),
                    Op::Load { d, base, i, .. } => r(*d) && s(*base) && s(*i),
                    Op::Store { base, i, v, .. } => s(*base) && s(*i) && s(*v),
                    Op::Addr { d, .. } => r(*d),
                    Op::Branch { a, b, to, .. } => s(*a) && s(*b) && (*to as usize) < n,
                    Op::Guard { a, b, trap, .. } => {
                        s(*a) && s(*b) && (*trap as usize) < m.traps.len()
                    }
                    Op::Jump { to } => (*to as usize) < n,
                    Op::Trap { trap } => (*trap as usize) < m.traps.len(),
                    Op::Exit { v } => s(*v),
                    Op::Call { f, args, d } => {
                        m.funcs.get(*f as usize).is_some_and(|g| !g.ops.is_empty())
                            && args.iter().all(|a| s(*a))
                            && d.iter().copied().all(r)
                    }
                    Op::Host { args, d, .. } => {
                        args.iter().all(|a| s(*a)) && d.iter().copied().all(r)
                    }
                    Op::Ret { v: a } => a.iter().all(|v| s(*v)),
                }) && matches!(
                    f.ops.last(),
                    Some(Op::Ret { .. } | Op::Trap { .. } | Op::Exit { .. } | Op::Jump { .. })
                )))
    })
}

/// The registers that calls must keep for a function in a group.
fn registers(f: &Func, ops: &[Op]) -> Vec<Reg> {
    if f.group == 0 {
        return Vec::new();
    }
    let mut all = f.params.clone();
    ops.iter().for_each(|op| writes(op, |r| all.push(r)));
    all.sort_unstable();
    all.dedup();
    all
}

/// The registers read by one instruction.
fn reads(op: &Op, mut f: impl FnMut(Reg)) {
    let mut src = |s: &Src| {
        if let Src::R(r) = s {
            f(*r);
        }
    };
    match op {
        Op::Set { s, .. } | Op::Un { a: s, .. } | Op::Cast { a: s, .. } | Op::Exit { v: s } => {
            src(s)
        }
        Op::Bin { a, b, .. }
        | Op::Branch { a, b, .. }
        | Op::Guard { a, b, .. }
        | Op::Load { base: a, i: b, .. } => {
            src(a);
            src(b);
        }
        Op::Store { base, i, v, .. } => {
            src(base);
            src(i);
            src(v);
        }
        Op::Call { args, .. } | Op::Host { args, .. } => {
            for a in args.iter() {
                src(a);
            }
        }
        Op::Ret { v } => {
            for a in v.iter() {
                src(a);
            }
        }
        _ => {}
    }
}

fn dest(prev: &Op) -> Option<Reg> {
    match prev {
        Op::Set { d, .. }
        | Op::Bin { d, .. }
        | Op::Un { d, .. }
        | Op::Cast { d, .. }
        | Op::Load { d, .. }
        | Op::Addr { d, .. } => Some(*d),
        _ => None,
    }
}

fn set_out(prev: &mut Op, d: Reg) -> bool {
    match prev {
        Op::Set { d: x, .. }
        | Op::Bin { d: x, .. }
        | Op::Un { d: x, .. }
        | Op::Cast { d: x, .. }
        | Op::Load { d: x, .. }
        | Op::Addr { d: x, .. } => {
            *x = d;
            true
        }
        _ => false,
    }
}

/// Drop moves that copy a register into another one where the producing
/// instruction can write the target directly.
fn prepare(ops: &[Op], nregs: usize) -> Vec<Op> {
    let mut uses = vec![0u32; nregs];
    for op in ops {
        reads(op, |r| uses[r as usize] += 1);
    }
    let mut target = vec![false; ops.len()];
    for op in ops {
        match op {
            Op::Branch { to, .. } | Op::Jump { to } => target[*to as usize] = true,
            _ => {}
        }
    }
    let mut map = vec![0u32; ops.len()];
    let mut out: Vec<Op> = Vec::with_capacity(ops.len());
    for (i, op) in ops.iter().enumerate() {
        if let Op::Set { d, s: Src::R(t) } = op
            && !target[i]
        {
            if d == t {
                map[i] = out.len() as u32;
                continue;
            }
            if uses[*t as usize] == 1 && out.last().is_some_and(|p| dest(p) == Some(*t)) {
                let p = out.last_mut().unwrap();
                if set_out(p, *d) {
                    map[i] = out.len() as u32;
                    continue;
                }
            }
        }
        map[i] = out.len() as u32;
        out.push(op.clone());
    }
    for op in &mut out {
        match op {
            Op::Branch { to, .. } | Op::Jump { to } => *to = map[*to as usize],
            _ => {}
        }
    }
    out
}

/// The operands and links of every instruction in one function.
fn links(ops: &[Op]) -> (Vec<Vec<u32>>, Vec<Vec<u32>>) {
    let n = ops.len();
    let mut pred: Vec<Vec<u32>> = vec![Vec::new(); n];
    let mut succ: Vec<Vec<u32>> = vec![Vec::new(); n];
    let mut edge = |from: usize, to: usize| {
        if to < n {
            succ[from].push(to as u32);
            pred[to].push(from as u32);
        }
    };
    for (i, op) in ops.iter().enumerate() {
        match op {
            Op::Branch { to, .. } => {
                edge(i, *to as usize);
                edge(i, i + 1);
            }
            Op::Jump { to } => edge(i, *to as usize),
            Op::Ret { .. } | Op::Trap { .. } | Op::Exit { .. } => {}
            _ => edge(i, i + 1),
        }
    }
    (pred, succ)
}

fn writes_reg(op: &Op, r: Reg) -> bool {
    let mut found = false;
    writes(op, |x| found |= x == r);
    found
}

fn reads_reg(op: &Op, r: Reg) -> bool {
    let mut found = false;
    reads(op, |x| found |= x == r);
    found
}

/// The definitions of `t` that reach the copy at `at`, or nothing when a path
/// reaches the copy without writing `t`.
fn reaching(ops: &[Op], pred: &[Vec<u32>], at: usize, t: Reg) -> Option<Vec<usize>> {
    let mut seen = vec![false; ops.len()];
    let mut queue: VecDeque<usize> = pred[at].iter().map(|p| *p as usize).collect();
    seen[at] = true;
    let mut defs = Vec::new();
    while let Some(i) = queue.pop_front() {
        if seen[i] {
            continue;
        }
        seen[i] = true;
        if writes_reg(&ops[i], t) {
            defs.push(i);
            continue;
        }
        if i == 0 {
            return None;
        }
        queue.extend(pred[i].iter().map(|p| *p as usize));
    }
    (!defs.is_empty()).then_some(defs)
}

/// Whether every path from a definition to the copy leaves the destination
/// alone. Also stops at another definition or a call.
fn separated(ops: &[Op], succ: &[Vec<u32>], from: usize, at: usize, d: Reg, t: Reg) -> bool {
    let mut seen = vec![false; ops.len()];
    let mut queue: VecDeque<usize> = succ[from].iter().map(|p| *p as usize).collect();
    while let Some(i) = queue.pop_front() {
        if i == at {
            continue;
        }
        if seen[i] {
            continue;
        }
        seen[i] = true;
        if writes_reg(&ops[i], d)
            || reads_reg(&ops[i], d)
            || writes_reg(&ops[i], t)
            || matches!(ops[i], Op::Call { .. })
        {
            return false;
        }
        queue.extend(succ[i].iter().map(|p| *p as usize));
    }
    true
}

/// One copy whose source can be written to its destination directly.
fn copy_at(ops: &[Op], nregs: usize) -> Option<(usize, Reg, Vec<usize>)> {
    let mut uses = vec![0u32; nregs];
    for op in ops {
        reads(op, |r| uses[r as usize] += 1);
    }
    let (pred, succ) = links(ops);
    for (at, op) in ops.iter().enumerate() {
        let Op::Set { d, s: Src::R(t) } = op else {
            continue;
        };
        if d == t || uses[*t as usize] != 1 {
            continue;
        }
        let Some(defs) = reaching(ops, &pred, at, *t) else {
            continue;
        };
        if defs.iter().any(|&f| {
            matches!(&ops[f], Op::Call { .. })
                || matches!(&ops[f], Op::Host { d: list, .. } if list.contains(d))
        }) {
            continue;
        }
        if defs.iter().all(|&f| separated(ops, &succ, f, at, *d, *t)) {
            return Some((at, *d, defs));
        }
    }
    None
}

fn retarget(op: &mut Op, from: Reg, to: Reg) {
    let dest = match op {
        Op::Set { d, .. }
        | Op::Bin { d, .. }
        | Op::Un { d, .. }
        | Op::Cast { d, .. }
        | Op::Load { d, .. }
        | Op::Addr { d, .. } => std::slice::from_mut(d),
        Op::Host { d, .. } => d,
        _ => return,
    };
    for d in dest {
        if *d == from {
            *d = to;
        }
    }
}

/// Remove one instruction and map jumps over it to the next one.
fn remove(ops: &[Op], at: usize) -> Vec<Op> {
    let mut map = vec![0u32; ops.len()];
    let mut out: Vec<Op> = Vec::with_capacity(ops.len() - 1);
    for (i, op) in ops.iter().enumerate() {
        map[i] = out.len() as u32;
        if i == at {
            continue;
        }
        out.push(op.clone());
    }
    for op in &mut out {
        match op {
            Op::Branch { to, .. } | Op::Jump { to } => *to = map[*to as usize],
            _ => {}
        }
    }
    out
}

/// Write a join copy's source directly to its destination. The source has one
/// read, and every path from each definition to the copy leaves the
/// destination alone, so the copy itself can go.
fn copies(ops: Vec<Op>, nregs: usize) -> Vec<Op> {
    if !ops
        .iter()
        .any(|op| matches!(op, Op::Set { s: Src::R(_), .. }))
    {
        return ops;
    }
    let mut ops = ops;
    for _ in 0..ops.len().min(128) {
        let Some((at, d, defs)) = copy_at(&ops, nregs) else {
            break;
        };
        let Op::Set { s: Src::R(t), .. } = ops[at] else {
            break;
        };
        for f in defs {
            retarget(&mut ops[f], t, d);
        }
        ops = remove(&ops, at);
    }
    ops
}

fn one(op: Op) -> Ins {
    match op {
        Op::Set { d, s } => Ins::Set { d, s },
        Op::Bin { op, ty, d, a, b } => Ins::Bin { op, ty, d, a, b },
        Op::Un { op, ty, d, a } => Ins::Un { op, ty, d, a },
        Op::Cast { from, to, d, a } => Ins::Cast { from, to, d, a },
        Op::Guard { op, ty, a, b, trap } => Ins::Guard { op, ty, a, b, trap },
        Op::Jump { to } => Ins::Jump { to },
        Op::Branch {
            op,
            ty,
            a,
            b,
            when,
            to,
        } => Ins::Branch {
            op,
            ty,
            a,
            b,
            when,
            to,
        },
        Op::Addr { d, at, data } => Ins::Addr { d, at, data },
        Op::Load { ty, d, base, i } => Ins::Load { ty, d, base, i },
        Op::Store { ty, base, i, v } => Ins::Store { ty, base, i, v },
        Op::Call { f, args, d } => Ins::Call { f, args, d },
        Op::Host { h, args, d } => Ins::Host { h, args, d },
        Op::Ret { v } => Ins::Ret { v },
        Op::Trap { trap } => Ins::Trap { trap },
        Op::Exit { v } => Ins::Exit { v },
    }
}

fn fusable(a: &Op, b: &Op) -> bool {
    match (a, b) {
        (Op::Bin { .. }, Op::Branch { .. } | Op::Guard { .. }) => true,
        (Op::Bin { d, .. }, Op::Store { v: Src::R(x), .. }) => d == x,
        (Op::Cast { d, .. }, Op::Store { v: Src::R(x), .. }) => d == x,
        _ => false,
    }
}

/// Join a binary or cast operation with the instruction that uses it.
fn fused(a: Op, b: Op) -> Ins {
    match (a, b) {
        (
            Op::Bin {
                op: bop,
                ty: bty,
                d,
                a: ba,
                b: bb,
            },
            Op::Branch {
                op,
                ty,
                a,
                b,
                when,
                to,
            },
        ) => Ins::BinBranch {
            bop,
            bty,
            d,
            ba,
            bb,
            op,
            ty,
            a,
            b,
            when,
            to,
        },
        (
            Op::Bin {
                op: bop,
                ty: bty,
                d,
                a: ba,
                b: bb,
            },
            Op::Guard { op, ty, a, b, trap },
        ) => Ins::BinGuard {
            bop,
            bty,
            d,
            ba,
            bb,
            op,
            ty,
            a,
            b,
            trap,
        },
        (
            Op::Bin {
                op: bop,
                ty: bty,
                d,
                a: ba,
                b: bb,
            },
            Op::Store { ty, base, i, .. },
        ) => Ins::BinStore {
            bop,
            bty,
            d,
            ba,
            bb,
            ty,
            base,
            i,
        },
        (Op::Cast { from, to, d, a }, Op::Store { ty, base, i, .. }) => Ins::CastStore {
            from,
            to,
            d,
            a,
            ty,
            base,
            i,
        },
        _ => unreachable!(),
    }
}

/// Join instructions that the loop can run as one step.
fn compile(ops: Vec<Op>) -> Vec<Ins> {
    let n = ops.len();
    let mut target = vec![false; n];
    for op in &ops {
        if let Op::Branch { to, .. } | Op::Jump { to } = op
            && (*to as usize) < n
        {
            target[*to as usize] = true;
        }
    }
    let mut map = vec![0u32; n];
    let mut out: Vec<Ins> = Vec::with_capacity(n);
    let mut it = ops.into_iter();
    let mut i = 0;
    while let Some(op) = it.next() {
        map[i] = out.len() as u32;
        if i + 1 < n && !target[i + 1] && fusable(&op, &it.as_slice()[0]) {
            let next = it.next().unwrap();
            out.push(fused(op, next));
            map[i + 1] = out.len() as u32;
            i += 2;
        } else {
            out.push(one(op));
            i += 1;
        }
    }
    for op in &mut out {
        match op {
            Ins::Branch { to, .. } | Ins::Jump { to } | Ins::BinBranch { to, .. } => {
                *to = map[*to as usize];
            }
            _ => {}
        }
    }
    out
}

/// One operand of a comparison in the facts below.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Operand {
    reg: bool,
    value: u64,
}
impl Operand {
    fn of(s: Src) -> Self {
        match s {
            Src::R(r) => Self {
                reg: true,
                value: r as u64,
            },
            Src::K(v) => Self {
                reg: false,
                value: v,
            },
        }
    }
}

/// A comparison whose result is known along every path to a point.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Pred {
    op: Bin,
    ty: Ty,
    a: Operand,
    b: Operand,
    truth: bool,
}
impl Pred {
    fn key(&self) -> (u8, u32, u8, u64, u8, u64, bool) {
        (
            self.op as u8,
            ty_code(self.ty),
            self.a.reg as u8,
            self.a.value,
            self.b.reg as u8,
            self.b.value,
            self.truth,
        )
    }
}

fn ty_code(ty: Ty) -> u32 {
    match ty {
        Ty::U(n) => u32::from(n),
        Ty::I(n) => 1000 + u32::from(n),
        Ty::F(n) => 2000 + u32::from(n),
        Ty::Bool => 3000,
        Ty::Unit => 3001,
        Ty::Named(n) => 4000 + u32::from(n),
        Ty::Any(n) => 10000 + u32::from(n),
    }
}

/// Register values and comparisons known on every path to one point.
#[derive(Clone, Default, PartialEq, Eq)]
struct Known {
    consts: Vec<(Reg, u64)>,
    preds: Vec<Pred>,
}
impl Known {
    fn get(&self, r: Reg) -> Option<u64> {
        let i = self.consts.binary_search_by_key(&r, |(r, _)| *r).ok()?;
        Some(self.consts[i].1)
    }
    fn value(&self, s: Src) -> Option<u64> {
        match s {
            Src::R(r) => self.get(r),
            Src::K(v) => Some(v),
        }
    }
    fn operand(&self, o: Operand) -> Option<u64> {
        if o.reg {
            self.get(o.value as Reg)
        } else {
            Some(o.value)
        }
    }
    /// Forget what is known about a register after it is written.
    fn set(&mut self, r: Reg, v: Option<u64>) {
        self.consts.retain(|(x, _)| *x != r);
        self.preds
            .retain(|p| !(p.a.reg && p.a.value == r as u64 || p.b.reg && p.b.value == r as u64));
        if let Some(v) = v {
            let i = self.consts.partition_point(|(x, _)| *x < r);
            self.consts.insert(i, (r, v));
        }
    }
    fn add(&mut self, p: Pred) {
        if let Err(i) = self.preds.binary_search_by_key(&p.key(), Pred::key) {
            self.preds.insert(i, p);
        }
    }
    fn meet(&self, other: &Known) -> Known {
        let consts = self
            .consts
            .iter()
            .filter(|(r, v)| other.get(*r) == Some(*v))
            .copied()
            .collect();
        let (mut i, mut j) = (0, 0);
        let mut preds = Vec::new();
        while i < self.preds.len() && j < other.preds.len() {
            match self.preds[i].key().cmp(&other.preds[j].key()) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => {
                    preds.push(self.preds[i]);
                    i += 1;
                    j += 1;
                }
            }
        }
        Known { consts, preds }
    }
    /// Whether every value here makes this comparison come out as said.
    fn implies(&self, p: &Pred) -> bool {
        if self.preds.binary_search_by_key(&p.key(), Pred::key).is_ok() {
            return true;
        }
        let (Some(a), Some(b)) = (self.operand(p.a), self.operand(p.b)) else {
            return false;
        };
        (bin(p.op, p.ty, a, b) != 0) == p.truth
    }
}

/// The facts after one operation that is not a branch.
fn transfer(k: &Known, op: &Op) -> Known {
    let mut out = k.clone();
    match op {
        Op::Set { d, s } => out.set(*d, k.value(*s)),
        Op::Bin { op, ty, d, a, b } => {
            let v = match (k.value(*a), k.value(*b)) {
                (Some(x), Some(y)) => Some(bin(*op, *ty, x, y)),
                _ => None,
            };
            out.set(*d, v);
        }
        Op::Un { op, ty, d, a } => {
            out.set(*d, k.value(*a).map(|x| un(*op, *ty, x)));
        }
        Op::Cast { from, to, d, a } => {
            out.set(*d, k.value(*a).map(|x| cast(*from, *to, x)));
        }
        Op::Load { d, .. } | Op::Addr { d, .. } => out.set(*d, None),
        Op::Host { d, .. } => {
            for r in d {
                out.set(*r, None);
            }
        }
        // The call may change any register that is not saved for the caller.
        Op::Call { .. } => {
            out.consts.clear();
            out.preds.clear();
        }
        _ => {}
    }
    out
}

enum Step {
    Branch {
        op: Bin,
        ty: Ty,
        a: Src,
        b: Src,
        when: bool,
        to: u32,
    },
    Guard {
        op: Bin,
        ty: Ty,
        a: Src,
        b: Src,
    },
    Jump(u32),
    End,
    Next,
}

struct GuardWalk<'a> {
    ops: &'a [Op],
    states: Vec<Option<Known>>,
    queue: VecDeque<usize>,
    queued: Vec<bool>,
    needed: Vec<bool>,
}
impl<'a> GuardWalk<'a> {
    fn new(ops: &'a [Op]) -> Self {
        let n = ops.len();
        Self {
            ops,
            states: vec![None; n],
            queue: VecDeque::new(),
            queued: vec![false; n],
            needed: vec![false; n],
        }
    }
    fn arrive(&mut self, i: usize, cand: Known) {
        if let Op::Guard { op, ty, a, b, .. } = &self.ops[i] {
            let p = Pred {
                op: *op,
                ty: *ty,
                a: Operand::of(*a),
                b: Operand::of(*b),
                truth: true,
            };
            if !cand.implies(&p) {
                self.needed[i] = true;
            }
        }
        match &mut self.states[i] {
            None => {
                self.states[i] = Some(cand);
                if !self.queued[i] {
                    self.queued[i] = true;
                    self.queue.push_back(i);
                }
            }
            Some(old) => {
                let new = old.meet(&cand);
                if *old != new {
                    *old = new;
                    if !self.queued[i] {
                        self.queued[i] = true;
                        self.queue.push_back(i);
                    }
                }
            }
        }
    }
    /// Mark guards that some path reaches with their comparison already true.
    fn run(mut self) -> Vec<bool> {
        let n = self.ops.len();
        if matches!(self.ops.first(), Some(Op::Guard { .. })) {
            self.needed[0] = true;
        }
        self.states[0] = Some(Known::default());
        self.queue.push_back(0);
        self.queued[0] = true;
        while let Some(i) = self.queue.pop_front() {
            self.queued[i] = false;
            let k = self.states[i].clone().unwrap();
            let step = match &self.ops[i] {
                Op::Branch {
                    op,
                    ty,
                    a,
                    b,
                    when,
                    to,
                } => Step::Branch {
                    op: *op,
                    ty: *ty,
                    a: *a,
                    b: *b,
                    when: *when,
                    to: *to,
                },
                Op::Guard { op, ty, a, b, .. } => Step::Guard {
                    op: *op,
                    ty: *ty,
                    a: *a,
                    b: *b,
                },
                Op::Jump { to } => Step::Jump(*to),
                Op::Ret { .. } | Op::Trap { .. } | Op::Exit { .. } => Step::End,
                _ => Step::Next,
            };
            match step {
                Step::Branch {
                    op,
                    ty,
                    a,
                    b,
                    when,
                    to,
                } => {
                    let p = Pred {
                        op,
                        ty,
                        a: Operand::of(a),
                        b: Operand::of(b),
                        truth: when,
                    };
                    let mut taken = k.clone();
                    taken.add(p);
                    self.arrive(to as usize, taken);
                    let mut fall = k;
                    fall.add(Pred { truth: !when, ..p });
                    if i + 1 < n {
                        self.arrive(i + 1, fall);
                    }
                }
                Step::Guard { op, ty, a, b } => {
                    let mut ok = k;
                    ok.add(Pred {
                        op,
                        ty,
                        a: Operand::of(a),
                        b: Operand::of(b),
                        truth: true,
                    });
                    if i + 1 < n {
                        self.arrive(i + 1, ok);
                    }
                }
                Step::Jump(to) => self.arrive(to as usize, k),
                Step::End => {}
                Step::Next => {
                    if i + 1 < n {
                        let next = transfer(&k, &self.ops[i]);
                        self.arrive(i + 1, next);
                    }
                }
            }
        }
        let mut needed = std::mem::take(&mut self.needed);
        self.loop_guards(&mut needed);
        needed
    }
    /// A guard in a loop may hold on entry and be the same check as the
    /// branch that goes back to the loop start.
    fn loop_guards(&self, needed: &mut [bool]) {
        if !needed.iter().any(|&b| b) {
            return;
        }
        let (pred, _) = links(self.ops);
        let mut remove = Vec::new();
        for (g, (&must, op)) in needed.iter().zip(self.ops.iter()).enumerate() {
            if !must {
                continue;
            }
            let Op::Guard {
                op: pop,
                ty: pty,
                a: pa,
                b: pb,
                ..
            } = op
            else {
                continue;
            };
            let (oa, ob) = (Operand::of(*pa), Operand::of(*pb));
            let p = Pred {
                op: *pop,
                ty: *pty,
                a: oa,
                b: ob,
                truth: true,
            };
            let mut back = None;
            for (b, op) in self.ops.iter().enumerate() {
                let Op::Branch {
                    op,
                    ty,
                    a,
                    b: x,
                    when: true,
                    to,
                } = op
                else {
                    continue;
                };
                if *to as usize >= b
                    || *to as usize >= g
                    || g >= b
                    || *to as usize == b + 1
                    || (Pred {
                        op: *op,
                        ty: *ty,
                        a: Operand::of(*a),
                        b: Operand::of(*x),
                        truth: true,
                    } != p)
                {
                    continue;
                }
                if back.is_some() {
                    back = None;
                    break;
                }
                back = Some((b, *to as usize));
            }
            let Some((b, h)) = back else {
                continue;
            };
            if (h..g).any(|i| {
                matches!(
                    self.ops[i],
                    Op::Branch { .. } | Op::Jump { .. } | Op::Call { .. }
                ) || oa.reg && writes_reg(&self.ops[i], oa.value as Reg)
                    || ob.reg && writes_reg(&self.ops[i], ob.value as Reg)
            }) {
                continue;
            }
            let mut pre = Vec::new();
            let mut bad = false;
            for &q in &pred[h] {
                let q = q as usize;
                if q == b {
                    continue;
                }
                if q + 1 != h || matches!(self.ops[q], Op::Branch { .. } | Op::Jump { .. }) {
                    bad = true;
                    break;
                }
                pre.push(q);
            }
            if bad || pre.is_empty() {
                continue;
            }
            let ok = pre.iter().all(|&q| {
                let Some(mut k) = self.states[q].clone() else {
                    return false;
                };
                k = transfer(&k, &self.ops[q]);
                for i in h..g {
                    k = transfer(&k, &self.ops[i]);
                }
                k.implies(&p)
            });
            if ok {
                remove.push(g);
            }
        }
        for g in remove {
            needed[g] = false;
        }
    }
}

/// Drop guards that no path can fail. Branch targets keep their meaning by
/// moving to the next instruction that stays.
fn prune(ops: Vec<Op>) -> Vec<Op> {
    if !ops.iter().any(|op| matches!(op, Op::Guard { .. })) {
        return ops;
    }
    let needed = GuardWalk::new(&ops).run();
    let mut map = vec![0u32; ops.len()];
    let mut out: Vec<Op> = Vec::with_capacity(ops.len());
    for (i, op) in ops.iter().enumerate() {
        map[i] = out.len() as u32;
        if matches!(op, Op::Guard { .. }) && !needed[i] {
            continue;
        }
        out.push(op.clone());
    }
    for op in &mut out {
        match op {
            Op::Branch { to, .. } | Op::Jump { to } => *to = map[*to as usize],
            _ => {}
        }
    }
    out
}
