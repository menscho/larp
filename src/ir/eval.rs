//! Run a register program inside the compiler, with fixed memory, bounded
//! work and no access to the system. Input and output are byte buffers.
use super::*;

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

pub struct Machine<'a> {
    m: &'a Module,
    regs: Vec<u64>,
    /// Constant data followed by zero-initialized storage.
    memory: Vec<u8>,
    input: &'a [u8],
    /// How far the operating system has handed out input, and how far the
    /// current stream has consumed it. Leaving a stream drops the difference.
    fed: usize,
    at: usize,
    /// The first argument's place in memory, and where each one ends.
    args: Vec<u64>,
    limit: usize,
    o: Outcome,
    /// What the entry function returned, if it did.
    result: Option<Vec<u64>>,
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

fn space(c: &u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

impl<'a> Machine<'a> {
    /// `None` when the program needs more storage than allowed.
    pub fn new(m: &'a Module, input: &'a [u8], args: &[String], limits: &Limits) -> Option<Self> {
        if m.storage > limits.storage {
            return None;
        }
        // Zeroed pages come straight from the system and cost nothing until used.
        let mut memory = vec![0; m.data.len() + m.storage as usize];
        memory[..m.data.len()].copy_from_slice(&m.data);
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
            regs: vec![0; m.regs.len()],
            memory,
            input,
            fed: 0,
            at: 0,
            args: places,
            limit: limits.output,
            o: Outcome::default(),
            result: None,
        })
    }

    /// Call one function with values for its parameters. Functions clear
    /// their own buffers, so calls do not influence each other.
    pub fn call(&mut self, f: u32, args: &[u64], fuel: u64) -> (End, u64) {
        for (p, v) in self.m.funcs[f as usize].params.iter().zip(args) {
            self.regs[*p as usize] = *v;
        }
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
    fn get(&self, s: Src) -> u64 {
        match s {
            Src::R(r) => self.regs[r as usize],
            Src::K(k) => k,
        }
    }
    #[inline(always)]
    fn read(&self, ty: Ty, at: usize) -> u64 {
        macro_rules! load {
            ($t:ty) => {{
                let bytes = &self.memory[at..at + size_of::<$t>()];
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
            _ => self.memory[at].into(),
        }
    }
    fn trap(&mut self, text: &str) -> End {
        self.o.err.extend_from_slice(text.as_bytes());
        self.o.err.push(b'\n');
        End::Exit(101)
    }

    fn go(&mut self, entry: u32, fuel: u64) -> End {
        let m = self.m;
        let mut stack: Vec<(&[Op], usize, &[Reg])> = Vec::new();
        let mut ops: &[Op] = &m.funcs[entry as usize].ops;
        let mut pc = 0;
        let mut left = fuel;
        self.result = None;
        let end = loop {
            if left == 0 {
                break End::Fuel;
            }
            left -= 1;
            let op = &ops[pc];
            pc += 1;
            match op {
                Op::Set { d, s } => self.regs[*d as usize] = self.get(*s),
                Op::Bin { op, ty, d, a, b } => {
                    self.regs[*d as usize] = bin(*op, *ty, self.get(*a), self.get(*b));
                }
                Op::Branch {
                    op,
                    ty,
                    a,
                    b,
                    when,
                    to,
                } => {
                    if (bin(*op, *ty, self.get(*a), self.get(*b)) != 0) == *when {
                        pc = *to as usize;
                    }
                }
                Op::Guard { op, ty, a, b, trap } => {
                    if bin(*op, *ty, self.get(*a), self.get(*b)) == 0 {
                        break self.trap(&m.traps[*trap as usize]);
                    }
                }
                Op::Load { ty, d, base, i } => {
                    let at = self.get(*base) + self.get(*i) * size(*ty);
                    self.regs[*d as usize] = self.read(*ty, at as usize);
                }
                Op::Store { ty, base, i, v } => {
                    let n = size(*ty) as usize;
                    let at = (self.get(*base) + self.get(*i) * n as u64) as usize;
                    let v = self.get(*v).to_le_bytes();
                    self.memory[at..at + n].copy_from_slice(&v[..n]);
                }
                Op::Jump { to } => pc = *to as usize,
                Op::Un { op, ty, d, a } => self.regs[*d as usize] = un(*op, *ty, self.get(*a)),
                Op::Cast { from, to, d, a } => {
                    self.regs[*d as usize] = cast(*from, *to, self.get(*a));
                }
                Op::Addr { d, at, data } => {
                    let base = if *data { 0 } else { m.data.len() as u64 };
                    self.regs[*d as usize] = base + u64::from(*at);
                }
                Op::Call { f, args, d } => {
                    let f = &m.funcs[*f as usize];
                    for (p, a) in f.params.iter().zip(args.iter()) {
                        self.regs[*p as usize] = self.get(*a);
                    }
                    stack.push((ops, pc, d));
                    (ops, pc) = (&f.ops, 0);
                }
                Op::Ret { v } => {
                    let Some((code, at, d)) = stack.pop() else {
                        let v: Vec<_> = v.iter().map(|v| self.get(*v)).collect();
                        let status = v.first().map_or(0, |v| *v as i32);
                        self.result = Some(v);
                        break End::Exit(status);
                    };
                    for (d, v) in d.iter().zip(v.iter()) {
                        self.regs[*d as usize] = self.get(*v);
                    }
                    (ops, pc) = (code, at);
                }
                Op::Trap { trap } => break self.trap(&m.traps[*trap as usize]),
                Op::Exit { v } => break End::Exit(self.get(*v) as i32),
                // Stop speculative evaluation before entering a native service.
                Op::Host {
                    h: Host::Sys(_), ..
                } => break End::Fuel,
                Op::Host { h, args, d } => {
                    let mut a = [0; 4];
                    for (x, s) in a.iter_mut().zip(args.iter()) {
                        *x = self.get(*s);
                    }
                    let (work, r) = self.host(*h, a);
                    left = left.saturating_sub(work);
                    for (d, v) in d.iter().zip(r) {
                        self.regs[*d as usize] = v;
                    }
                    if self.o.out.len() + self.o.err.len() > self.limit {
                        break End::Output;
                    }
                }
            }
        };
        self.o.steps = fuel - left;
        end
    }

    fn put(&mut self, fd: u64, bytes: &[u8]) {
        let out = if fd == 1 {
            &mut self.o.out
        } else {
            &mut self.o.err
        };
        // One byte past the limit is enough to stop the program.
        let n = bytes.len().min(self.limit + 1);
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
        let span = |at: u64, n: u64| at as usize..(at + n) as usize;
        let mut r = [0; 3];
        let mut work = 0;
        match h {
            Host::Write | Host::PutS => {
                let bytes = self.memory[span(a[1], a[2].min(self.limit as u64 + 1))].to_vec();
                work = bytes.len() as u64 / 16;
                self.put(a[0], &bytes);
                if h == Host::PutS && a[3] != 0 {
                    self.put(a[0], b"\n");
                }
            }
            Host::PutU => self.item(a[0], a[1].to_string(), a[2]),
            Host::PutI => self.item(a[0], (a[1] as i64).to_string(), a[2]),
            Host::PutB => self.item(a[0], (a[1] != 0).to_string(), a[2]),
            Host::PutF(ty) => self.item(a[0], show_float(ty, a[1]), a[2]),
            Host::PutFixed => {
                self.item(a[0], show_fixed(f64::from_bits(a[1]), a[2] as usize), a[3]);
            }
            Host::Read => {
                self.o.read = true;
                let n = (self.input.len() - self.fed).min(a[1] as usize);
                self.memory[a[0] as usize..][..n]
                    .copy_from_slice(&self.input[self.fed..self.fed + n]);
                self.fed += n;
                work = n as u64 / 16;
                r[0] = n as u64;
            }
            Host::Digits(_) | Host::Line | Host::Word => {
                self.o.read = true;
                // A zeroed state marks the first call of a stream.
                if std::mem::replace(&mut self.memory[a[0] as usize], 1) == 0 {
                    self.at = self.fed;
                }
                let before = self.at;
                if let Host::Digits(checked) = h {
                    let [status, v] = self.digits(checked, a[2] as usize);
                    (r[0], r[1]) = (status, v);
                } else {
                    let (status, from, n) =
                        self.text_item(h == Host::Line, a[2] as usize, a[3] as usize);
                    self.memory[a[1] as usize..][..n].copy_from_slice(&self.input[from..from + n]);
                    r = [status, a[1], n as u64];
                }
                work = (self.at - before) as u64 / 4;
            }
            Host::Parse(ty) => {
                let [code, bits] = parse_text(ty, &self.memory[span(a[0], a[1])]);
                (r[0], r[1]) = (code, bits);
                work = a[1];
            }
            Host::Sort(ty) => {
                let n = size(ty) as usize;
                let mut items = Vec::with_capacity(a[1] as usize);
                for i in 0..a[1] as usize {
                    let v = self.read(ty, a[0] as usize + i * n);
                    items.push((sort_key(ty, v), v));
                }
                arrange(&mut items);
                for (i, (_, v)) in items.iter().enumerate() {
                    let at = a[0] as usize + i * n;
                    self.memory[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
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
                let bytes = &self.memory[span(a[0], a[1])];
                work = a[1] / 16;
                r[0] = if h == Host::Count8 {
                    bytes.iter().filter(|b| **b == a[2] as u8).count() as u64
                } else {
                    memchr::memchr(a[2] as u8, bytes).map_or(a[1], |i| i as u64)
                };
            }
            Host::Sum8 => {
                work = a[1] / 16;
                r[0] = self.memory[span(a[0], a[1])]
                    .iter()
                    .map(|b| u64::from(*b))
                    .sum();
            }
            Host::Zero => {
                work = a[1] / 16;
                self.memory[span(a[0], a[1])].fill(0);
            }
            Host::Copy => {
                work = a[1] / 16;
                self.memory.copy_within(span(a[0], a[1]), a[2] as usize);
            }
            Host::Equal => {
                work = a[1] / 16;
                r[0] = (self.memory[span(a[0], a[1])] == self.memory[span(a[2], a[3])]).into();
            }
            Host::Dict => {
                let at = a[0] as usize;
                self.memory[at..at + 32 + 4 * (1 + a[3] as usize)].fill(0);
                for (i, v) in a[1..].iter().enumerate() {
                    self.memory[at + 8 * (i + 1)..][..8].copy_from_slice(&v.to_le_bytes());
                }
                work = a[3] / 2;
            }
            Host::Slot => {
                work = 4 + a[2] / 8;
                r[0] = self.slot(a[0] as usize, span(a[1], a[2]), a[3] != 0);
            }
            Host::Key => {
                let key = self.key(a[0] as usize, a[1] as usize);
                (r[0], r[1]) = (key.start as u64, key.len() as u64);
            }
            Host::Cut => {
                let text = &self.memory[span(a[0], a[1])];
                let (start, size) = cut(text, a[2], a[3]);
                work = (start + size) as u64 / 16;
                (r[0], r[1]) = (a[0] + start as u64, size as u64);
            }
            Host::Utf8 => {
                work = a[1] / 16;
                r[0] = std::str::from_utf8(&self.memory[span(a[0], a[1])])
                    .map_or(u64::MAX, |s| s.chars().count() as u64);
            }
            Host::Hex => {
                let mut text = String::new();
                for b in &self.memory[span(a[0], a[1].min(self.limit as u64))] {
                    text.push_str(&format!("{b:02x}"));
                }
                text.push('\n');
                work = a[1];
                self.put(1, text.as_bytes());
            }
            Host::Sys(_) => unreachable!(),
            Host::Flush => {}
            Host::Vector(_) => unreachable!("native loop kernel"),
        }
        (work, r)
    }

    /// The bytes of one key in the layout of `dict.c`.
    fn key(&self, at: usize, i: usize) -> std::ops::Range<usize> {
        let word = |k: usize| self.read(U64, at + 8 * k) as usize;
        let ends = at + 32 + 4 * (word(3) + 1);
        let end = |i: usize| self.read(Ty::U(32), ends + 4 * i) as usize;
        let bytes = ends + 4 * word(1);
        bytes + if i > 0 { end(i - 1) } else { 0 }..bytes + end(i)
    }
    fn slot(&mut self, at: usize, key: std::ops::Range<usize>, add: bool) -> u64 {
        let word = |k: usize| self.read(U64, at + 8 * k);
        let (len, keys, room, mask) = (word(0), word(1), word(2), word(3));
        let mut h = crate::memory::Quick::default();
        std::hash::Hasher::write(&mut h, &self.memory[key.clone()]);
        let mut i = std::hash::Hasher::finish(&h) & mask;
        loop {
            match self.read(Ty::U(32), at + 32 + 4 * i as usize) {
                0 if !add => return len,
                0 => break,
                k if self.memory[self.key(at, k as usize - 1)] == self.memory[key.clone()] => {
                    return k - 1;
                }
                _ => i = (i + 1) & mask,
            }
        }
        let used = match len {
            0 => 0,
            n => {
                let last = self.key(at, n as usize - 1);
                last.end - self.key(at, 0).start
            }
        };
        if len == keys || key.len() > room as usize - used {
            return u64::MAX;
        }
        let ends = at + 32 + 4 * (mask as usize + 1);
        let to = ends + 4 * keys as usize + used;
        let end = (used + key.len()) as u32;
        self.memory.copy_within(key, to);
        self.memory[ends + 4 * len as usize..][..4].copy_from_slice(&end.to_le_bytes());
        self.memory[at + 32 + 4 * i as usize..][..4]
            .copy_from_slice(&(len as u32 + 1).to_le_bytes());
        self.memory[at..at + 8].copy_from_slice(&(len + 1).to_le_bytes());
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
            let have = &input[self.at..self.fed];
            if !line && n == 0 {
                let skip = have.iter().take_while(|c| space(c)).count();
                if skip > 0 {
                    self.at += skip;
                    continue;
                }
            }
            let ends = |c: &u8| if line { *c == b'\n' } else { space(c) };
            n += have[n..].iter().take_while(|c| !ends(c)).count();
            let more = n == have.len();
            let cr = line && have[..n].last() == Some(&b'\r');
            if n - usize::from(cr) > limit {
                return (2, 0, 0);
            }
            if more && self.refill((cap - n).min(65536)) {
                continue;
            }
            if n == have.len() && n == 0 {
                return (0, 0, 0);
            }
            let from = self.at;
            self.at += n + usize::from(line && n < have.len());
            return (1, from, n - usize::from(cr));
        }
    }

    /// The whole input is present, so the scan itself needs no buffer.
    fn digits(&mut self, checked: Option<Ty>, cap: usize) -> [u64; 2] {
        let rest = &self.input[self.at..];
        let Some(skip) = rest.iter().position(|c| !space(c)) else {
            self.at = self.input.len();
            self.fed = self.at;
            return [0, 0];
        };
        let rest = &rest[skip..];
        let n = rest.iter().position(space).unwrap_or(rest.len());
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

/// Where a word or a separated piece starts in a text, and its length.
fn cut(text: &[u8], separator: u64, index: u64) -> (usize, usize) {
    let words = separator == SPACES;
    let ends = |b: u8| match words {
        true => matches!(b, b' ' | b'\t' | b'\r' | b'\n'),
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
