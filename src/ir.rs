//! A small typed register program. The evaluator and the built-in code
//! generator both consume it, and `bin`, `un` and `cast` define its arithmetic.
//!
//! Integer registers always hold a canonical 64-bit value: zero-extended for
//! unsigned types and bool, sign-extended for signed types. Floats are bits.
use crate::{syntax::Span, types::*};

pub mod arm64;
mod asm;
pub mod build;
pub mod eval;
#[cfg(larp_jit)]
pub mod jit;
pub(crate) mod native;
pub mod opt;
pub mod wasm;
pub mod x64;

pub type Reg = u32;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Src {
    R(Reg),
    K(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Min,
    Max,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// Whether the signed 64-bit sum, difference or product fits. Only guards
    /// ask for it.
    Adds,
    Subs,
    Muls,
}
impl Bin {
    pub fn parse(op: &str) -> Option<Self> {
        Some(match op {
            "+" => Self::Add,
            "-" => Self::Sub,
            "*" => Self::Mul,
            "/" => Self::Div,
            "%" => Self::Rem,
            "&" => Self::And,
            "|" => Self::Or,
            "^" => Self::Xor,
            "<<" => Self::Shl,
            ">>" => Self::Shr,
            "min" => Self::Min,
            "max" => Self::Max,
            "==" => Self::Eq,
            "!=" => Self::Ne,
            "<" => Self::Lt,
            "<=" => Self::Le,
            ">" => Self::Gt,
            ">=" => Self::Ge,
            _ => return None,
        })
    }
    pub fn compares(self) -> bool {
        self as u8 >= Self::Eq as u8
    }
    /// The comparison that knows whether a signed result fits.
    pub fn exact(self) -> Self {
        match self {
            Self::Add => Self::Adds,
            Self::Sub => Self::Subs,
            _ => Self::Muls,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Un {
    Neg,
    Not,
    Popcnt,
    Clz,
    Ctz,
    Abs,
    Sqrt,
    /// The same bits in a register of the other kind. The type is the new one.
    Bits,
    /// The same number, with a promise of the builder that it is not negative.
    Natural,
}

/// Services outside the register machine. Addresses are arena offsets in the
/// evaluator and pointers in native code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    /// fd address length
    Write,
    /// fd value last. The last item of a line adds a line feed.
    PutU,
    PutI,
    PutB,
    PutF(Ty),
    /// fd address length last
    PutS,
    /// fd f64 digits last
    PutFixed,
    /// address capacity -> bytes read, zero at the end
    Read,
    /// state buffer capacity -> status value. Status 0 ends the stream, 1
    /// yields a value and 2 reports malformed input. A type means checked.
    Digits(Option<Ty>),
    /// state buffer capacity -> status address length
    Line,
    Word,
    /// address length -> code bits. Code 0 is success, 1 malformed, 2 range.
    Parse(Ty),
    /// address length
    Sort(Ty),
    ArgCount,
    /// index -> address length
    Arg,
    /// address length key -> matches, or the first index
    Count8,
    Find8,
    /// address length -> total
    Sum8,
    /// address bytes
    Zero,
    /// Clear a list range, returning complete pages where possible.
    Release,
    /// source length destination
    Copy,
    /// a length b length -> equal
    Equal,
    Less,
    /// dict keys bytes mask. Prepare an empty dict.
    Dict,
    /// dict address length add -> position
    Slot,
    /// dict index -> address length
    Key,
    /// dict. Prepare an empty dict that grows.
    Table,
    /// Like Slot and Key, for a dict of either kind.
    SlotAny,
    KeyAny,
    /// destination value -> length. Write a number as text.
    Show(Ty),
    /// destination f64 digits -> length
    ShowFixed,
    /// address length separator index -> address length
    Cut,
    /// address length -> scalar count or u64 maximum
    Utf8,
    /// address length
    Hex,
    Flush,
    /// Native-only loop kernel, introduced after evaluation and checking.
    Vector(&'static str),
    Sys(build::system::Sys),
    /// A function of a library, by its place in `Module::natives`.
    Native(u32),
    /// Run each part of a parallel call with this function, which gets the
    /// address of the job and the number of the part. Without threads the
    /// result is false, and the program runs them itself.
    Parts(u32),
}

#[derive(Clone, Debug)]
pub enum Op {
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
    /// Stop with a trap unless `a op b` holds.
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
    /// Go to `to` when `a op b` equals `when`.
    Branch {
        op: Bin,
        ty: Ty,
        a: Src,
        b: Src,
        when: bool,
        to: u32,
    },
    /// The address of constant data, or of zero-initialized storage.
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
}

pub fn writes(op: &Op, mut f: impl FnMut(Reg)) {
    match op {
        Op::Set { d, .. }
        | Op::Un { d, .. }
        | Op::Cast { d, .. }
        | Op::Bin { d, .. }
        | Op::Load { d, .. }
        | Op::Addr { d, .. } => f(*d),
        Op::Call { d, .. } | Op::Host { d, .. } => d.iter().copied().for_each(f),
        _ => {}
    }
}

/// Bytes reserved for the scanner state of one stream.
pub const STATE: u64 = 64;

/// The default limit for an item of (lines) and (words).
pub const LONGEST: u64 = 1 << 20;

/// The buffer of a stream. A text item needs two bytes more to show its end,
/// and short items still arrive in large reads.
pub fn room(op: &str, cap: u64) -> u64 {
    match op {
        "lines" | "words" => (cap + 2).max(8192),
        _ => cap,
    }
}

/// How many calls of functions that can call each other may be active.
pub const NEST: u64 = 100_000;
/// The most bytes of buffers in one such function.
pub const ACTIVATION: u64 = 64 << 20;
/// The most address space that growing memory can reserve.
pub const ARENA: u64 = 1 << 46;
/// What a list without a limit can hold, and one in a recursive function.
pub const GROWTH: u64 = 1 << 30;
pub const LOCAL: u64 = 32 << 20;
/// The most bytes that a list with a limit can hold.
pub const LARGEST: u64 = 1 << 40;
/// The widest text of a number.
pub const SHOWN: u64 = 336;

/// Address space for so many bytes that grow.
pub fn region(bytes: u64) -> u64 {
    bytes.max(4096).next_power_of_two()
}

/// A dict that grows keeps its index, the ends of its keys and their bytes in
/// three regions, one after the other. Its second word is marked.
pub const TABLE: [u64; 3] = [ENDS, 4 * KEYS, ROOM];
pub const MARK: u64 = 1 << 63;
pub const KEYS: u64 = 1 << 26;
pub const ENDS: u64 = 1 << 30;
pub const ROOM: u64 = 1 << 30;
/// The mask of its first index.
pub const FIRST: u64 = 15;

#[derive(Clone, Default)]
pub struct Func {
    pub ops: Vec<Op>,
    pub params: Vec<Reg>,
    pub returns: Vec<Ty>,
    /// Functions that can call each other share a number, others have zero.
    /// Their last parameter counts the active calls of the group, from zero.
    pub group: u32,
    /// It runs rarely, so its code stays out of the callers.
    pub rare: bool,
}

/// A function that the loader finds in a library.
#[derive(Clone)]
pub struct Native {
    /// `__imp_LIBRARY!NAME`, as the linker expects it.
    pub symbol: String,
    /// Which of the first four arguments are floats, and whether the result is.
    pub floats: u32,
    pub float: bool,
    /// Where the program declares it, if it does.
    pub at: Option<u32>,
}
impl Native {
    pub fn parts(&self) -> (&str, &str) {
        self.symbol[6..].split_once('!').unwrap()
    }
    /// The declaration, or the start of the program for that of a module.
    pub fn span(&self) -> Span {
        let at = self.at.unwrap_or(0);
        Span { start: at, end: at }
    }
}

/// Equal regions of growing memory at `start`, each `1 << shift` bytes.
/// Elements never move, and only the pages in use are resident.
#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub start: u64,
    pub shift: u32,
    /// Size of one recursive storage frame, zero for expandable regions.
    pub frame: u32,
    pub count: u64,
}
impl Area {
    pub fn end(&self) -> u64 {
        self.start + (self.count << self.shift)
    }
}

/// Registers are numbered across the whole module and hold one value each. A
/// call inside a group of mutual callers keeps the registers of its caller.
#[derive(Clone, Default)]
pub struct Module {
    pub funcs: Vec<Func>,
    pub entry: u32,
    pub regs: Vec<Ty>,
    pub data: Vec<u8>,
    pub storage: u32,
    /// Cursor and free list heads after the arena address, in bytes.
    pub heap_state: u32,
    /// Growing memory, in order. If there is any, storage begins with a word
    /// for its address.
    pub areas: Vec<Area>,
    pub traps: Vec<String>,
    pub natives: Vec<Native>,
    /// Memory holds the objects of the plain form.
    pub objects: bool,
}
impl Module {
    /// Whether threads run parts of it, each with its own storage.
    pub fn threads(&self) -> bool {
        let mut ops = self.funcs.iter().flat_map(|f| f.ops.iter());
        ops.any(|op| {
            matches!(
                op,
                Op::Host {
                    h: Host::Parts(_),
                    ..
                }
            )
        })
    }
    /// Bytes of address space to reserve.
    pub fn arena(&self) -> u64 {
        self.areas.last().map_or(0, Area::end)
    }
    fn calls(&self, any: impl Fn(Host) -> bool) -> bool {
        let mut ops = self.funcs.iter().flat_map(|f| f.ops.iter());
        ops.any(|op| matches!(op, Op::Host { h, .. } if any(*h)))
    }
    /// Whether any function reads standard input.
    pub fn reads(&self) -> bool {
        use Host::{Digits, Line, Read, Word};
        self.calls(|h| matches!(h, Read | Digits(_) | Line | Word))
    }
    /// Whether any function reads the arguments.
    pub fn takes(&self) -> bool {
        self.calls(|h| matches!(h, Host::Arg | Host::ArgCount))
    }
}

/// The separator that stands for any white space.
pub const SPACES: u64 = 256;

/// The words that a dict occupies, and its index size minus one.
pub fn dict(keys: u64, bytes: u64) -> (u64, u64) {
    let mask = (2 * keys).next_power_of_two() - 1;
    let bytes = 4 * (mask + 1) + 4 * keys + bytes;
    (4 + bytes.div_ceil(8), mask)
}

/// A stable sort by the first number. One small function serves every caller.
pub fn arrange(items: &mut Vec<(u64, u64)>) {
    let mut next = vec![(0, 0); items.len()];
    for shift in (0..64).step_by(8) {
        let mut ends = [0usize; 256];
        for v in items.iter() {
            ends[(v.0 >> shift) as usize & 255] += 1;
        }
        if ends.contains(&items.len()) {
            continue;
        }
        let mut sum = 0;
        for n in &mut ends {
            sum += std::mem::replace(n, sum);
        }
        for v in items.iter() {
            let at = &mut ends[(v.0 >> shift) as usize & 255];
            next[*at] = *v;
            *at += 1;
        }
        std::mem::swap(items, &mut next);
    }
}

/// The bytes that one buffer element occupies. Flags are not packed here.
pub fn size(ty: Ty) -> u64 {
    u64::from(ty.bits() / 8)
}

pub fn extend(ty: Ty, v: u64) -> u64 {
    match ty {
        Ty::U(8) => v as u8 as u64,
        Ty::U(16) => v as u16 as u64,
        Ty::U(32) | Ty::F(32) => v as u32 as u64,
        Ty::I(8) => v as i8 as u64,
        Ty::I(16) => v as i16 as u64,
        Ty::I(32) => v as i32 as u64,
        _ => v,
    }
}

fn float<T: PartialOrd + Copy>(op: Bin, x: T, y: T, negative: bool) -> Result<T, bool> {
    // A NaN operand yields the other one, and -0 orders below +0.
    #[allow(clippy::eq_op)]
    let (xn, yn) = (x != x, y != y);
    Err(match op {
        Bin::Min | Bin::Max => {
            let less = if op == Bin::Min { x < y } else { x > y };
            let more = if op == Bin::Min { y < x } else { y > x };
            let first = less || !more && (yn || !xn && negative == (op == Bin::Min));
            return Ok(if first { x } else { y });
        }
        Bin::Eq => x == y,
        Bin::Ne => x != y,
        Bin::Lt => x < y,
        Bin::Le => x <= y,
        Bin::Gt => x > y,
        _ => x >= y,
    })
}

/// Guards run before division and shifts, so their operands are in range.
#[inline(always)]
pub fn bin(op: Bin, ty: Ty, a: u64, b: u64) -> u64 {
    match ty {
        Ty::F(64) => {
            let (x, y) = (f64::from_bits(a), f64::from_bits(b));
            match op {
                Bin::Add => (x + y).to_bits(),
                Bin::Sub => (x - y).to_bits(),
                Bin::Mul => (x * y).to_bits(),
                Bin::Div => (x / y).to_bits(),
                _ => match float(op, x, y, x.is_sign_negative()) {
                    Ok(v) => v.to_bits(),
                    Err(b) => b.into(),
                },
            }
        }
        Ty::F(_) => {
            let (x, y) = (f32::from_bits(a as u32), f32::from_bits(b as u32));
            let v = match op {
                Bin::Add => x + y,
                Bin::Sub => x - y,
                Bin::Mul => x * y,
                Bin::Div => x / y,
                _ => match float(op, x, y, x.is_sign_negative()) {
                    Ok(v) => v,
                    Err(b) => return b.into(),
                },
            };
            v.to_bits().into()
        }
        _ => {
            let signed = matches!(ty, Ty::I(_));
            let (x, y) = (a as i64, b as i64);
            let less = if signed { x < y } else { a < b };
            let v = match op {
                Bin::Add => a.wrapping_add(b),
                Bin::Sub => a.wrapping_sub(b),
                Bin::Mul => a.wrapping_mul(b),
                Bin::Div if signed => x.checked_div(y).unwrap_or(0) as u64,
                Bin::Rem if signed => x.checked_rem(y).unwrap_or(0) as u64,
                Bin::Div => a.checked_div(b).unwrap_or(0),
                Bin::Rem => a.checked_rem(b).unwrap_or(0),
                Bin::And => a & b,
                Bin::Or => a | b,
                Bin::Xor => a ^ b,
                Bin::Shl => a << (b & 63),
                Bin::Shr if signed => (x >> (b & 63)) as u64,
                Bin::Shr => a >> (b & 63),
                Bin::Min => return if less { a } else { b },
                Bin::Max => return if less { b } else { a },
                Bin::Eq => return (a == b).into(),
                Bin::Ne => return (a != b).into(),
                Bin::Lt => return less.into(),
                Bin::Ge => return (!less).into(),
                Bin::Le => return (less || a == b).into(),
                Bin::Gt => return (!less && a != b).into(),
                Bin::Adds => return x.checked_add(y).is_some().into(),
                Bin::Subs => return x.checked_sub(y).is_some().into(),
                Bin::Muls => return x.checked_mul(y).is_some().into(),
            };
            extend(ty, v)
        }
    }
}

pub fn un(op: Un, ty: Ty, a: u64) -> u64 {
    let bits = u32::from(ty.bits());
    let raw = if bits == 64 { a } else { a & ((1 << bits) - 1) };
    match (op, ty) {
        (Un::Bits | Un::Natural, _) => a,
        (Un::Neg, Ty::F(64)) => a ^ 1 << 63,
        (Un::Neg, Ty::F(_)) => a ^ 1 << 31,
        (Un::Neg, _) => extend(ty, a.wrapping_neg()),
        (Un::Abs, Ty::F(_)) => raw & !(1 << (bits - 1)),
        (Un::Abs, _) => extend(ty, (a as i64).wrapping_abs() as u64),
        (Un::Sqrt, Ty::F(64)) => f64::from_bits(a).sqrt().to_bits(),
        (Un::Sqrt, _) => f32::from_bits(a as u32).sqrt().to_bits().into(),
        (Un::Not, Ty::Bool) => a ^ 1,
        (Un::Not, _) => extend(ty, !a),
        (Un::Popcnt, _) => raw.count_ones().into(),
        (Un::Clz, _) => (raw.leading_zeros() - (64 - bits)).into(),
        (Un::Ctz, _) => raw.trailing_zeros().min(bits).into(),
    }
}

/// Float to integer conversions follow a range guard.
pub fn cast(from: Ty, to: Ty, a: u64) -> u64 {
    let wide = match from {
        Ty::F(64) => f64::from_bits(a),
        Ty::F(_) => f32::from_bits(a as u32).into(),
        _ => 0.0,
    };
    match (from, to) {
        (Ty::F(_), Ty::F(64)) => wide.to_bits(),
        (Ty::F(64), Ty::F(_)) => (wide as f32).to_bits().into(),
        (Ty::F(_), Ty::F(_)) => a,
        (Ty::F(_), Ty::Bool) => (wide != 0.0).into(),
        (Ty::F(_), Ty::I(_)) => extend(to, wide as i64 as u64),
        (Ty::F(_), _) => extend(to, wide as u64),
        (Ty::I(_), Ty::F(64)) => (a as i64 as f64).to_bits(),
        (Ty::I(_), Ty::F(_)) => (a as i64 as f32).to_bits().into(),
        (_, Ty::F(64)) => (a as f64).to_bits(),
        (_, Ty::F(_)) => (a as f32).to_bits().into(),
        (_, Ty::Bool) => (a != 0).into(),
        _ => extend(to, a),
    }
}

/// Between two equally near texts of the shortest length, take the even one.
/// The standard formatter always takes the larger.
fn even(digits: &str, exp: &str, v: f64, ty: Ty) -> String {
    let places = digits.len().saturating_sub(2);
    let one = format!("{v:.*e}", places + 1);
    let odd = digits.as_bytes()[digits.len() - 1] % 2 == 1;
    // Every double has fewer than 770 significant digits.
    let tie = || {
        let all = format!("{v:.770e}");
        let all = all.split_once('e').unwrap().0.trim_end_matches('0');
        all.ends_with('5') && all.len() == places + 3
    };
    if odd && one.split_once('e').is_some_and(|(d, _)| d.ends_with('5')) && tie() {
        let mut lower = digits.as_bytes().to_vec();
        *lower.last_mut().unwrap() -= 1;
        let lower = String::from_utf8(lower).unwrap();
        let text = format!("{lower}e{exp}");
        let same = match ty {
            Ty::F(32) => text.parse::<f32>().is_ok_and(|x| f64::from(x) == v),
            _ => text.parse::<f64>().is_ok_and(|x| x == v),
        };
        if same {
            return lower;
        }
    }
    digits.to_owned()
}

/// The shortest digits that read back exactly. Exponents below -4 or above 16
/// use scientific form.
pub fn show_float(ty: Ty, bits: u64) -> String {
    let (v, text) = if ty == Ty::F(32) {
        let v = f32::from_bits(bits as u32);
        (f64::from(v), format!("{:e}", v.abs()))
    } else {
        let v = f64::from_bits(bits);
        (v, format!("{:e}", v.abs()))
    };
    if v.is_nan() {
        return "nan".into();
    }
    let sign = if v.is_sign_negative() { "-" } else { "" };
    if v.is_infinite() {
        return format!("{sign}inf");
    }
    let (digits, exp) = text.split_once('e').unwrap();
    let digits = &even(digits, exp, v.abs(), ty);
    let exp: i32 = exp.parse().unwrap();
    if !(-4..17).contains(&exp) {
        let mark = if exp < 0 { '-' } else { '+' };
        return format!("{sign}{digits}e{mark}{:02}", exp.abs());
    }
    let digits = digits.replace('.', "");
    let point = exp + 1;
    if point <= 0 {
        return format!("{sign}0.{}{digits}", "0".repeat(-point as usize));
    }
    let point = point as usize;
    if digits.len() <= point {
        return format!("{sign}{digits}{}", "0".repeat(point - digits.len()));
    }
    format!("{sign}{}.{}", &digits[..point], &digits[point..])
}

/// A fixed number of decimals. The standard formatter rounds exactly.
pub fn show_fixed(v: f64, digits: usize) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    format!("{v:.digits$}")
}

/// Decimal text to a number, with the codes of Host::Parse.
pub fn parse_text(ty: Ty, text: &[u8]) -> [u64; 2] {
    let signed = matches!(ty, Ty::I(_));
    let minus = text.first() == Some(&b'-') && (signed || ty.float());
    let digits = &text[usize::from(minus)..];
    if !ty.float() {
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
            return [1, 0];
        }
        let v = digits.iter().try_fold(0i128, |v, c| {
            let v = v * 10 + i128::from(c - b'0');
            (v <= 1 << 64).then_some(v)
        });
        let Some(v) = v.map(|v| if minus { -v } else { v }) else {
            return [2, 0];
        };
        let bits = v as u64;
        let back = if signed {
            i128::from(bits as i64)
        } else {
            bits.into()
        };
        return if back == v && extend(ty, bits) == bits {
            [0, bits]
        } else {
            [2, 0]
        };
    }
    // Check the grammar, then use the standard parser, which rounds once.
    let run = |at: usize| {
        digits[at..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
    };
    let mut at = run(0);
    let mut good = at > 0;
    if digits.get(at) == Some(&b'.') {
        let n = run(at + 1);
        good &= n > 0;
        at += 1 + n;
    }
    if matches!(digits.get(at), Some(b'e' | b'E')) {
        at += 1 + usize::from(matches!(digits.get(at + 1), Some(b'+' | b'-')));
        let n = run(at);
        good &= n > 0;
        at += n;
    }
    if !good || at != digits.len() {
        return [1, 0];
    }
    let text = std::str::from_utf8(text).unwrap_or("");
    let (bits, finite) = if ty == Ty::F(32) {
        let v: f32 = text.parse().unwrap_or(f32::NAN);
        (v.to_bits().into(), v.is_finite())
    } else {
        let v: f64 = text.parse().unwrap_or(f64::NAN);
        (v.to_bits(), v.is_finite())
    };
    if finite { [0, bits] } else { [2, 0] }
}

/// A total order for sorting: NaN last, and -0 before +0.
pub fn sort_key(ty: Ty, v: u64) -> u64 {
    match ty {
        Ty::I(_) => v ^ 1 << 63,
        Ty::F(n) => {
            let wide = if n == 64 {
                f64::from_bits(v)
            } else {
                f32::from_bits(v as u32).into()
            };
            let bits = wide.to_bits();
            if wide.is_nan() {
                u64::MAX
            } else if bits >> 63 == 1 {
                !bits
            } else {
                bits | 1 << 63
            }
        }
        _ => v,
    }
}
