//! Regular expressions. A pattern is a literal, so it becomes the code of a
//! small machine here, and `_re_run` in the library is that machine.
use super::*;

/// A set of bytes. The number tells which longer characters belong to it, whose
/// first bytes are then in the set: 0 none, 1 all, 2 letters and digits, 3 the
/// others.
#[derive(Clone, PartialEq)]
struct Set([u64; 4], u8);
#[derive(Clone)]
enum Re {
    Set(Set),
    Seq(Vec<Self>),
    Any(Vec<Self>),
    Many(Box<Self>, u32, u32, bool),
    Group(usize, Box<Self>),
    Look(bool, Box<Self>),
    Back(usize),
    Edge(u8),
}
pub struct Regex {
    pub code: Vec<u8>,
    /// For each group its name, and whether every match sets it.
    pub groups: Vec<(Option<String>, bool)>,
    pub bytes: bool,
}

// The codes of the machine, as in _re_run.
const DONE: u8 = 0;
const SET: u8 = 1;
const RUN: u8 = 2;
const SPLIT: u8 = 3;
const JUMP: u8 = 4;
const SAVE: u8 = 5;
const LOOK: u8 = 6;
const BACK: u8 = 7;
const MARK: u8 = 8;
const MOVED: u8 = 9;
const CHAR: u8 = 10;
const EDGE: u8 = 11;

const FOREVER: u32 = 65535;
/// Larger patterns are most likely a mistake, and jumps have 16 bits.
const LARGEST: usize = 30000;

impl Set {
    const fn new() -> Self {
        Self([0; 4], 0)
    }
    fn add(&mut self, c: u8) {
        self.0[usize::from(c >> 6)] |= 1 << (c & 63);
    }
    fn has(&self, c: u8) -> bool {
        self.0[usize::from(c >> 6)] >> (c & 63) & 1 != 0
    }
    fn join(&mut self, other: &Self) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a |= b;
        }
        self.1 = match (self.1, other.1) {
            (a, b) if a == b => a,
            (0, a) | (a, 0) => a,
            _ => 1,
        };
    }
    fn longer(&mut self, kind: u8) {
        self.1 = kind;
        if kind > 0 {
            (0xc0..=0xff).for_each(|c| self.add(c));
        }
    }
    fn full() -> Self {
        Self([u64::MAX; 4], 1)
    }
    fn code(&self, out: &mut Vec<u8>) {
        out.push(self.1);
        self.0.iter().for_each(|w| out.extend(w.to_le_bytes()));
    }
}

struct Reader<'t> {
    rest: std::iter::Peekable<std::str::Chars<'t>>,
    groups: Vec<(Option<String>, bool)>,
    bytes: bool,
    fold: bool,
    lines: bool,
    dot: bool,
    spaced: bool,
    depth: u32,
}
type Read<X> = std::result::Result<X, String>;

impl Reader<'_> {
    fn eat(&mut self, c: char) -> bool {
        self.rest.next_if_eq(&c).is_some()
    }
    fn either(&mut self) -> Read<Re> {
        self.depth += 1;
        if self.depth > 40 {
            return Err("the pattern is too deep".into());
        }
        let mut all = vec![self.sequence()?];
        while self.eat('|') {
            all.push(self.sequence()?);
        }
        self.depth -= 1;
        Ok(if all.len() == 1 {
            all.remove(0)
        } else {
            Re::Any(all)
        })
    }
    fn sequence(&mut self) -> Read<Re> {
        let mut all = Vec::new();
        loop {
            match self.rest.peek() {
                None | Some('|' | ')') => return Ok(Re::Seq(all)),
                Some(c) if self.spaced && c.is_ascii_whitespace() => {
                    self.rest.next();
                    continue;
                }
                Some('#') if self.spaced => {
                    while self.rest.next().is_some_and(|c| c != '\n') {}
                    continue;
                }
                _ => {}
            }
            let Some(item) = self.item()? else { continue };
            all.push(self.repeated(item)?);
        }
    }
    fn repeated(&mut self, item: Re) -> Read<Re> {
        let mut item = item;
        let mut first = true;
        loop {
            let (lo, hi) = match self.rest.peek() {
                Some('*') => (0, FOREVER),
                Some('+') => (1, FOREVER),
                Some('?') => (0, 1),
                Some('{') => {
                    let Some(ends) = self.count()? else {
                        return Ok(item);
                    };
                    ends
                }
                _ => return Ok(item),
            };
            if !first {
                return Err("multiple repeat".into());
            }
            self.rest.next();
            if matches!(item, Re::Edge(_) | Re::Look(..)) {
                return Err("nothing to repeat".into());
            }
            first = false;
            let lazy = self.eat('?');
            if !lazy && self.rest.peek() == Some(&'+') {
                return Err("possessive repeats are not supported".into());
            }
            item = Re::Many(Box::new(item), lo, hi, !lazy);
        }
    }
    /// The numbers in {lo,hi}, up to the closing brace. None for plain text.
    fn count(&mut self) -> Read<Option<(u32, u32)>> {
        let mut ahead = self.rest.clone();
        ahead.next();
        let text: String = ahead.by_ref().take_while(|c| *c != '}').collect();
        let (lo, hi) = text.split_once(',').unwrap_or((&text, &text));
        let good = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
        if !good(lo) || !good(hi) || text.is_empty() {
            return Ok(None);
        }
        let number = |s: &str, or: u32| match s {
            "" => Ok(or),
            _ => s
                .parse()
                .ok()
                .filter(|n| *n < 1000)
                .ok_or("a repeat is too large"),
        };
        let (lo, hi) = (number(lo, 0)?, number(hi, FOREVER)?);
        if lo > hi {
            return Err("min repeat greater than max repeat".into());
        }
        for _ in 0..text.len() + 1 {
            self.rest.next();
        }
        Ok(Some((lo, hi)))
    }
    fn letter(&self, c: char) -> Read<Re> {
        let code = u32::from(c);
        if self.fold && code > 127 {
            return Err("only ASCII characters are supported with IGNORECASE".into());
        }
        if self.bytes || code < 128 {
            let mut set = Set::new();
            set.add(code as u8);
            if self.fold && code < 128 {
                set.add((code as u8).to_ascii_lowercase());
                set.add((code as u8).to_ascii_uppercase());
            }
            return Ok(Re::Set(set));
        }
        let one = |b: u8| {
            let mut set = Set::new();
            set.add(b);
            Re::Set(set)
        };
        Ok(Re::Seq(c.to_string().bytes().map(one).collect()))
    }
    /// All characters except those of a set.
    fn except(&self, set: &Set) -> Set {
        let mut r = Set::new();
        if self.bytes {
            (0..=255).filter(|c| !set.has(*c)).for_each(|c| r.add(c));
            return r;
        }
        (0..128).filter(|c| !set.has(*c)).for_each(|c| r.add(c));
        r.longer([1, 0, 3, 2][usize::from(set.1)]);
        r
    }
    fn class(&self, c: char) -> Option<Set> {
        let mut set = Set::new();
        for b in 0..128u8 {
            let yes = match c.to_ascii_lowercase() {
                'd' => b.is_ascii_digit(),
                'w' => b.is_ascii_alphanumeric() || b == b'_',
                's' => matches!(b, 9..=13 | 32) || !self.bytes && matches!(b, 28..=31),
                _ => return None,
            };
            if yes {
                set.add(b);
            }
        }
        if c.eq_ignore_ascii_case(&'w') && !self.bytes {
            set.longer(2);
        }
        Some(if c.is_ascii_uppercase() {
            self.except(&set)
        } else {
            set
        })
    }
    /// A character after a backslash that stands for one character.
    fn escape(&mut self, c: char) -> Read<char> {
        Ok(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'f' => '\x0c',
            'v' => '\x0b',
            'a' => '\x07',
            '0' => '\0',
            'x' => {
                let text: String = self.rest.by_ref().take(2).collect();
                let code = u8::from_str_radix(&text, 16).map_err(|_| "bad escape \\x")?;
                char::from(code)
            }
            c if c.is_ascii_alphanumeric() => {
                return Err(format!("the escape \\{c} is not supported"));
            }
            c => c,
        })
    }
    fn brackets(&mut self) -> Read<Re> {
        let (not, mut set) = (self.eat('^'), Set::new());
        let mut first = true;
        loop {
            let c = self.rest.next().ok_or("unterminated character set")?;
            if c == ']' && !first {
                break;
            }
            first = false;
            let from = if c == '\\' {
                let c = self.rest.next().ok_or("bad escape at the end")?;
                if let Some(other) = self.class(c) {
                    set.join(&other);
                    continue;
                }
                if c == 'b' { '\x08' } else { self.escape(c)? }
            } else {
                c
            };
            let mut ahead = self.rest.clone();
            let range = ahead.next() == Some('-') && ahead.next().is_some_and(|c| c != ']');
            let to = if range {
                self.rest.next();
                match self.rest.next() {
                    Some('\\') => {
                        let c = self.rest.next().ok_or("bad escape at the end")?;
                        if self.class(c).is_some() {
                            return Err("bad character range".into());
                        }
                        self.escape(c)?
                    }
                    Some(c) => c,
                    None => return Err("unterminated character set".into()),
                }
            } else {
                from
            };
            if from > to {
                return Err("bad character range".into());
            }
            if u32::from(to) > 127 && !self.bytes {
                return Err("only ASCII characters are supported in [...]".into());
            }
            for c in u32::from(from)..=u32::from(to) {
                let c = c as u8;
                set.add(c);
                if self.fold && c < 128 {
                    set.add(c.to_ascii_lowercase());
                    set.add(c.to_ascii_uppercase());
                }
            }
        }
        Ok(Re::Set(if not { self.except(&set) } else { set }))
    }
    fn item(&mut self) -> Read<Option<Re>> {
        let c = self.rest.next().ok_or("the pattern ends too early")?;
        Ok(Some(match c {
            '.' => {
                let mut set = Set::new();
                if !self.dot {
                    set.add(b'\n');
                }
                Re::Set(self.except(&set))
            }
            '[' => self.brackets()?,
            '(' => return self.group(),
            '^' => Re::Edge(if self.lines { 1 } else { 0 }),
            '$' => Re::Edge(if self.lines { 3 } else { 2 }),
            '*' | '+' | '?' => return Err("nothing to repeat".into()),
            '\\' => {
                let c = self.rest.next().ok_or("bad escape at the end")?;
                match c {
                    'A' => Re::Edge(0),
                    'Z' => Re::Edge(4),
                    'b' => Re::Edge(5),
                    'B' => Re::Edge(6),
                    '1'..='9' => {
                        let n = c as usize - 48;
                        if n > self.groups.len() || self.fold {
                            return Err("this group reference is not supported".into());
                        }
                        Re::Back(n)
                    }
                    _ => match self.class(c) {
                        Some(set) => Re::Set(set),
                        None => {
                            let c = self.escape(c)?;
                            self.letter(c)?
                        }
                    },
                }
            }
            c => self.letter(c)?,
        }))
    }
    fn group(&mut self) -> Read<Option<Re>> {
        let close = |p: &mut Self, r: Re| match p.eat(')') {
            true => Ok(Some(r)),
            false => Err("missing ), unterminated subpattern".to_string()),
        };
        let mut name = None;
        if self.eat('?') {
            match self.rest.next() {
                Some(':') => {
                    let r = self.either()?;
                    return close(self, r);
                }
                Some(c @ ('=' | '!')) => {
                    let before = self.groups.len();
                    let r = self.either()?;
                    if self.groups.len() > before {
                        return Err("groups in a lookahead are not supported".into());
                    }
                    return close(self, Re::Look(c == '=', Box::new(r)));
                }
                Some('#') => {
                    while self.rest.next().is_some_and(|c| c != ')') {}
                    return Ok(None);
                }
                Some('P') if self.eat('<') => {
                    let text: String = self.rest.by_ref().take_while(|c| *c != '>').collect();
                    if self.groups.iter().any(|g| g.0.as_ref() == Some(&text)) {
                        return Err(format!("the group {text} exists twice"));
                    }
                    name = Some(text);
                }
                _ => return Err("this kind of group is not supported".into()),
            }
        }
        self.groups.push((name, false));
        let n = self.groups.len();
        let r = self.either()?;
        close(self, Re::Group(n, Box::new(r)))
    }
}

impl Re {
    fn empty(&self) -> bool {
        match self {
            Self::Set(_) => false,
            Self::Seq(all) => all.iter().all(Self::empty),
            Self::Any(all) => all.iter().any(Self::empty),
            Self::Many(r, lo, ..) => *lo == 0 || r.empty(),
            Self::Group(_, r) => r.empty(),
            Self::Look(..) | Self::Back(_) | Self::Edge(_) => true,
        }
    }
    /// The bytes that a match which is not empty can start with.
    fn first(&self, out: &mut Set) {
        match self {
            Self::Set(s) => out.join(s),
            Self::Seq(all) => {
                for r in all {
                    r.first(out);
                    if !r.empty() {
                        break;
                    }
                }
            }
            Self::Any(all) => all.iter().for_each(|r| r.first(out)),
            Self::Many(r, ..) | Self::Group(_, r) => r.first(out),
            Self::Back(_) => out.join(&Set::full()),
            Self::Look(..) | Self::Edge(_) => {}
        }
    }
    /// Mark the groups that every match sets.
    fn certain(&self, groups: &mut [(Option<String>, bool)]) {
        match self {
            Self::Seq(all) => all.iter().for_each(|r| r.certain(groups)),
            Self::Many(r, lo, ..) if *lo > 0 => r.certain(groups),
            Self::Group(n, r) => {
                groups[n - 1].1 = true;
                r.certain(groups);
            }
            _ => {}
        }
    }
    /// The code, where `next` can start what follows if that is not empty.
    fn code(&self, out: &mut Vec<u8>, marks: &mut u8, next: Option<&Set>) -> Read<()> {
        if out.len() > LARGEST {
            return Err("the pattern is too large".into());
        }
        let hole = |out: &mut Vec<u8>| {
            out.extend([0, 0]);
            out.len() - 2
        };
        let fill = |out: &mut Vec<u8>, at: usize| {
            let to = (out.len() as u16).to_le_bytes();
            out[at..at + 2].copy_from_slice(&to);
        };
        match self {
            Self::Set(s) => {
                let only: Vec<u8> = (0..=255).filter(|c| s.has(*c)).collect();
                if let [c] = only[..] {
                    out.extend([CHAR, c]);
                } else {
                    out.push(SET);
                    s.code(out);
                }
            }
            Self::Seq(all) => {
                for (i, r) in all.iter().enumerate() {
                    let rest = Self::Seq(all[i + 1..].to_vec());
                    let mut set = Set::new();
                    rest.first(&mut set);
                    let after = match (rest.empty(), next) {
                        (false, _) => Some(&set),
                        (true, Some(n)) => {
                            set.join(n);
                            Some(&set)
                        }
                        (true, None) => None,
                    };
                    r.code(out, marks, after)?;
                }
            }
            Self::Any(all) => {
                let mut ends = Vec::new();
                for (i, r) in all.iter().enumerate() {
                    if i + 1 == all.len() {
                        r.code(out, marks, next)?;
                        break;
                    }
                    out.extend([SPLIT, 1]);
                    let other = hole(out);
                    r.code(out, marks, next)?;
                    out.push(JUMP);
                    ends.push(hole(out));
                    fill(out, other);
                }
                ends.into_iter().for_each(|at| fill(out, at));
            }
            Self::Many(r, lo, hi, greedy) => {
                if let (Self::Set(s), true) = (&**r, greedy) {
                    // Nothing that follows can take what a run gives back.
                    let apart = next.is_some_and(|n| (0..=255).all(|c| !(s.has(c) && n.has(c))));
                    out.extend([RUN, apart.into()]);
                    out.extend((*lo as u16).to_le_bytes());
                    out.extend((*hi as u16).to_le_bytes());
                    s.code(out);
                    return Ok(());
                }
                for _ in 0..*lo {
                    r.code(out, marks, None)?;
                }
                let first = u8::from(*greedy);
                if *hi == FOREVER {
                    let mark = *marks;
                    *marks = mark.checked_add(1).ok_or("the pattern is too large")?;
                    let head = (out.len() as u16).to_le_bytes();
                    out.extend([SPLIT, first]);
                    let end = hole(out);
                    if r.empty() {
                        out.extend([MARK, mark]);
                    }
                    r.code(out, marks, None)?;
                    // A round without progress is the last one.
                    let moved = r.empty().then(|| {
                        out.extend([MOVED, mark]);
                        hole(out)
                    });
                    out.push(JUMP);
                    out.extend(head);
                    fill(out, end);
                    moved.into_iter().for_each(|at| fill(out, at));
                } else {
                    let mut ends = Vec::new();
                    for _ in *lo..*hi {
                        out.extend([SPLIT, first]);
                        ends.push(hole(out));
                        r.code(out, marks, None)?;
                    }
                    ends.into_iter().for_each(|at| fill(out, at));
                }
            }
            Self::Group(n, r) => {
                out.extend([SAVE, 2 * *n as u8]);
                r.code(out, marks, next)?;
                out.extend([SAVE, 2 * *n as u8 + 1]);
            }
            Self::Look(yes, r) => {
                out.extend([LOOK, (*yes).into()]);
                let end = hole(out);
                r.code(out, marks, None)?;
                out.push(DONE);
                fill(out, end);
            }
            Self::Back(n) => out.extend([BACK, 2 * *n as u8]),
            Self::Edge(k) => out.extend([EDGE, *k]),
        }
        Ok(())
    }
}

/// The header is the number of words for positions, whether a match can be
/// empty, whether it is text, the set of first bytes, and the place of the table of letters.
const HEADER: usize = 37;

/// The letters and digits above 127, as pairs of a first and a last one.
fn letters() -> Vec<u8> {
    let mut all: Vec<[u32; 2]> = Vec::new();
    // Nothing above this is a letter.
    for c in (128..0x32400).filter(|c| char::from_u32(*c).is_some_and(char::is_alphanumeric)) {
        match all.last_mut() {
            Some(last) if last[1] + 1 == c => last[1] = c,
            _ => all.push([c, c]),
        }
    }
    let mut out = (all.len() as u64).to_le_bytes().to_vec();
    out.extend(all.iter().flatten().flat_map(|c| c.to_le_bytes()));
    out
}

pub fn compile(text: &str, flags: &str, bytes: bool) -> Read<Regex> {
    let mut text = text;
    let mut flags = flags.to_string();
    if let Some((some, rest)) = text.strip_prefix("(?").and_then(|t| t.split_once(')'))
        && !some.is_empty()
        && some.chars().all(|c| "imsxau".contains(c))
    {
        flags.push_str(some);
        text = rest;
    }
    let has = |c| flags.contains(c);
    let mut p = Reader {
        rest: text.chars().peekable(),
        groups: Vec::new(),
        bytes,
        fold: has('i'),
        lines: has('m'),
        dot: has('s'),
        spaced: has('x'),
        depth: 0,
    };
    let re = p.either()?;
    if p.rest.next().is_some() {
        return Err("unbalanced parenthesis".into());
    }
    if p.groups.len() > 60 {
        return Err("the pattern has too many groups".into());
    }
    let mut groups = p.groups;
    re.certain(&mut groups);
    let (mut code, mut marks) = (vec![0; HEADER], 0);
    re.code(&mut code, &mut marks, None)?;
    code.push(DONE);
    if code.len() > LARGEST {
        return Err("the pattern is too large".into());
    }
    let mut first = Set::new();
    re.first(&mut first);
    let slots = 2 * (groups.len() + 1) + usize::from(marks);
    code[0] = u8::try_from(slots).map_err(|_| "the pattern is too large")?;
    code[1] = re.empty().into();
    let mut set = Vec::new();
    first.code(&mut set);
    code[2..35].copy_from_slice(&set);
    code[2] = (!bytes).into();
    let used = code.len();
    if !bytes
        && text.contains('\\')
        && ["\\w", "\\W", "\\b", "\\B"]
            .iter()
            .any(|s| text.contains(s))
    {
        code[35..HEADER].copy_from_slice(&(used as u16).to_le_bytes());
        code.extend(letters());
    }
    Ok(Regex {
        code,
        groups,
        bytes,
    })
}

/// What replaces a match.
enum New<'a> {
    Parts(Vec<std::result::Result<String, usize>>),
    Call(&'a Node<'a>),
}

/// What happens with each match and the place before it.
type Each<'a, 'f> = dyn FnMut(&mut Plain<'a>, &Value, [Src; 2]) -> Result<()> + 'f;

impl<'a> Plain<'a> {
    /// The pattern behind a literal, by its number.
    pub fn pattern(&mut self, n: &'a Node<'a>, flags: Option<&'a Node<'a>>) -> Result<usize> {
        let key = std::ptr::from_ref(n) as usize;
        if let Some(i) = self.patterns.iter().position(|p| p.0 == key) {
            return Ok(i);
        }
        let (text, bytes) = match (&n.form, n.call()) {
            (Form::Text(s), _) => (&**s, false),
            (_, Ok(("bytes", [text]))) => match &text.form {
                Form::Text(s) => (&**s, true),
                _ => return self.plain(n, "a pattern must be a literal"),
            },
            _ => return self.plain(n, "a pattern must be a literal"),
        };
        let mut letters = String::new();
        if let Some(f) = flags {
            self.flags_of(f, &mut letters)?;
        }
        let found = compile(text, &letters, bytes).map_err(|e| n.span.err("E_PATTERN", e))?;
        self.patterns.push((key, found));
        Ok(self.patterns.len() - 1)
    }
    fn flags_of(&self, n: &'a Node<'a>, out: &mut String) -> Result<()> {
        if let Ok(("|", [a, b])) = n.call() {
            self.flags_of(a, out)?;
            return self.flags_of(b, out);
        }
        let path = self.path(n).unwrap_or_default();
        out.push(match path.strip_prefix("re.") {
            Some("I" | "IGNORECASE") => 'i',
            Some("M" | "MULTILINE") => 'm',
            Some("S" | "DOTALL") => 's',
            Some("X" | "VERBOSE") => 'x',
            Some("A" | "ASCII") => 'a',
            _ => return self.plain(n, "this flag is not supported"),
        });
        Ok(())
    }
    /// The pattern of a call of re.compile.
    pub fn compiled(&mut self, n: &'a Node<'a>) -> Result<Option<usize>> {
        let Ok(("call", [f, args @ ..])) = n.call() else {
            return Ok(None);
        };
        if self.path(f).is_none_or(|s| s != "re.compile") {
            return Ok(None);
        }
        match args {
            [x] => self.pattern(x, None).map(Some),
            [x, f] => self.pattern(x, Some(value_of(f, "flags"))).map(Some),
            _ => self.plain(n, "re.compile takes a pattern and flags"),
        }
    }
    /// A function of re, whose first argument is the pattern.
    pub fn re_call(&mut self, name: &str, args: &'a [Node<'a>], n: &'a Node<'a>) -> Result<Value> {
        let [pattern, rest @ ..] = args else {
            return self.plain(n, "a pattern is missing");
        };
        let count = if name == "sub" { 2 } else { 1 };
        let (mut flags, mut rest) = (None, rest.iter().collect::<Vec<_>>());
        rest.retain(|a| match a.call() {
            Ok(("named", [k, v])) if k.is("flags") => {
                flags = Some(v);
                false
            }
            _ => true,
        });
        // Flags come last, but sub and split have a number before them.
        if !matches!(name, "sub" | "split") && rest.len() > count {
            flags = rest.pop();
        }
        let i = self.pattern(pattern, flags)?;
        self.re_method(i, name, &rest, n)
    }
    /// The text to search, of the same kind as the pattern.
    fn subject(&mut self, i: usize, v: &Value, at: Span) -> Result<Value> {
        let v = self.unwrap(v, at);
        let v = self.solo(&v, mix::STR | mix::BYTES, "R_TYPE", at);
        let v = match self.patterns[i].1.bytes {
            true => self.view(&v, at)?,
            false if v.t == T::Any => self.zero(T::Str),
            false if v.t == T::Str => v,
            false => return self.wrong(at, "str, as the pattern is one", v.t),
        };
        Ok(self.keep(&v))
    }
    fn find_in(&mut self, i: usize, t: &Value, args: [Src; 3], at: Span) -> Result<Value> {
        let code = self.patterns[i].1.code.clone();
        let code = self.b.text(&code).base;
        let [from, how, bar] = args.map(|p| Value::new(T::Int, &[p]));
        let code = Value::new(T::Int, &[code]);
        let t = Value::new(T::Str, &t.p);
        let caps = self.lib("_re_find", &[code, t, from, how, bar], at)?;
        Ok(self.keep(&caps))
    }
    fn found(i: usize, caps: &Value, t: &Value) -> Value {
        Value::new(T::Found(i as u32), &[caps.p[0], t.p[0], t.p[1]])
    }
    pub fn re_match(&mut self, i: usize, how: &str, v: &Value, n: &'a Node<'a>) -> Result<Value> {
        let t = self.subject(i, v, n.span)?;
        let how = ["search", "match", "fullmatch"]
            .iter()
            .position(|s| *s == how);
        let Some(how) = how else {
            return self.plain(n, "a pattern does not have this method here");
        };
        let args = [0, how as u64, u64::MAX].map(Src::K);
        let caps = self.find_in(i, &t, args, n.span)?;
        let c = self.cell_at(n, "found");
        let found = Self::found(i, &caps, &t);
        self.merge(c, found.t, "a match", n.span)?;
        let len = self.length(&caps);
        let tag = self.b.bin(Bin::Ne, U64, len, Src::K(0));
        let mut p = vec![tag];
        p.extend(found.p);
        Ok(Value { t: T::Opt(c), p })
    }
    /// Run code for every match.
    fn matches(
        &mut self,
        i: usize,
        t: &Value,
        most: Option<Src>,
        at: Span,
        f: &mut Each<'a, '_>,
    ) -> Result<()> {
        let none = Src::K(u64::MAX);
        let (from, bar) = (self.start(Src::K(0)), self.start(none));
        let done = self.start(Src::K(0));
        let (head, stop) = (self.b.label(), self.b.label());
        self.b.mark(head);
        if let Some(most) = most {
            self.b.branch(Bin::Ge, I64, Src::R(done), most, true, stop);
            let next = self.b.bin(Bin::Add, I64, Src::R(done), Src::K(1));
            self.b.set(done, next);
        }
        let args = [Src::R(from), Src::K(0), Src::R(bar)];
        let caps = self.find_in(i, t, args, at)?;
        let len = self.length(&caps);
        self.b.branch(Bin::Eq, U64, len, Src::K(0), true, stop);
        let ends = [0, 1].map(|k| self.element(&caps, Src::K(k)).p[0]);
        f(self, &Self::found(i, &caps, t), ends)?;
        // After an empty match the next one must not be the same.
        let empty = self.b.bin(Bin::Eq, I64, ends[0], ends[1]);
        let next = self.pick(empty, ends[1], none);
        self.b.set(bar, next);
        self.b.set(from, ends[1]);
        self.b.jump(head);
        self.b.mark(stop);
        Ok(())
    }
    fn text_type(&self, i: usize) -> T {
        if self.patterns[i].1.bytes {
            T::Bytes
        } else {
            T::Str
        }
    }
    /// A part of the text, where a group without one counts as empty.
    fn part_or_empty(&mut self, m: &Value, k: usize, at: Span) -> Result<Value> {
        let T::Found(i) = m.t else { unreachable!() };
        let list = Value::new(T::List(self.int_cell), &m.p[..1]);
        let t = Value::new(self.text_type(i as usize), &m.p[1..]);
        self.lib("_re_part", &[t, list, Self::int(2 * k as i64)], at)
    }
    pub fn re_method(
        &mut self,
        i: usize,
        name: &str,
        args: &[&'a Node<'a>],
        n: &'a Node<'a>,
    ) -> Result<Value> {
        let at = n.span;
        let groups = self.patterns[i].1.groups.len();
        match (name, args) {
            ("match" | "search" | "fullmatch", [x]) => {
                let v = self.load_at(x)?;
                self.re_match(i, name, &v, n)
            }
            ("findall" | "finditer", [x]) => {
                let v = self.load_at(x)?;
                let t = self.subject(i, &v, x.span)?;
                let c = self.cell_at(n, "all");
                let list = self.empty(T::List(c), 0);
                self.matches(i, &t, None, at, &mut |p, m, _| {
                    let v = match (name, groups) {
                        ("finditer", _) => m.clone(),
                        (_, 0) => p.part_or_empty(m, 0, at)?,
                        (_, 1) => p.part_or_empty(m, 1, at)?,
                        _ => {
                            let all: Result<Vec<_>> =
                                (1..=groups).map(|k| p.part_or_empty(m, k, at)).collect();
                            p.pack(n, &all?)
                        }
                    };
                    p.append(&list, &v, at)
                })?;
                Ok(list)
            }
            ("split", [x, most @ ..]) if groups == 0 && most.len() < 2 => {
                let v = self.load_at(x)?;
                let t = self.subject(i, &v, x.span)?;
                let most = self.most(most.first().copied(), "maxsplit")?;
                let c = self.cell_at(n, "all");
                let list = self.empty(T::List(c), 0);
                self.pieces_of(i, &t, most, &list, at, &mut |_, _| Ok(()))?;
                Ok(list)
            }
            ("sub", [new, x, most @ ..]) if most.len() < 2 => {
                let new = self.replacement(i, new)?;
                let v = self.load_at(x)?;
                let t = self.subject(i, &v, x.span)?;
                let most = self.most(most.first().copied(), "count")?;
                let c = self.cell_at(n, "pieces");
                let list = self.empty(T::List(c), 0);
                let kind = self.text_type(i);
                self.pieces_of(i, &t, most, &list, at, &mut |p, m| match &new {
                    New::Parts(all) => {
                        for part in all {
                            let v = match part {
                                Ok(s) => Value::new(kind, &p.literal(s).p),
                                Err(k) => p.part_or_empty(m, *k, at)?,
                            };
                            p.append(&list, &v, at)?;
                        }
                        Ok(())
                    }
                    New::Call(f) => {
                        let v = p.apply(f, std::slice::from_ref(m))?;
                        let v = p.unwrap(&v, f.span);
                        if v.t != kind && v.t != T::Any {
                            return p.wrong(f.span, "a text from this function", v.t);
                        }
                        let v = p.coerce(&v, kind, f.span);
                        p.append(&list, &v, at)
                    }
                })?;
                let sep = self.zero(kind);
                self.lib("_join", &[sep, list], at)
            }
            _ => self.plain(
                n,
                "a pattern does not have this method or these arguments here",
            ),
        }
    }
    /// A limit, where 0 means none.
    fn most(&mut self, n: Option<&'a Node<'a>>, name: &str) -> Result<Option<Src>> {
        let Some(n) = n else { return Ok(None) };
        let v = self.whole(value_of(n, name))?;
        let none = self.b.bin(Bin::Eq, I64, v.p[0], Src::K(0));
        Ok(Some(self.pick(none, Src::K(i64::MAX as u64), v.p[0])))
    }
    /// Collect the text between the matches, and something for each match.
    fn pieces_of(
        &mut self,
        i: usize,
        t: &Value,
        most: Option<Src>,
        list: &Value,
        at: Span,
        f: &mut dyn FnMut(&mut Self, &Value) -> Result<()>,
    ) -> Result<()> {
        let last = self.start(Src::K(0));
        let piece = |p: &mut Self, to: Src| {
            let from = p.b.bin(Bin::Add, U64, t.p[0], Src::R(last));
            let len = p.b.bin(Bin::Sub, U64, to, Src::R(last));
            p.append(list, &Value::new(t.t, &[from, len]), at)
        };
        self.matches(i, t, most, at, &mut |p, m, ends| {
            piece(p, ends[0])?;
            f(p, m)?;
            p.b.set(last, ends[1]);
            Ok(())
        })?;
        piece(self, t.p[1])
    }
    fn replacement(&mut self, i: usize, n: &'a Node<'a>) -> Result<New<'a>> {
        let text = match (&n.form, n.call()) {
            (Form::Text(s), _) => s,
            (_, Ok(("bytes", [text]))) => match &text.form {
                Form::Text(s) => s,
                _ => return self.plain(n, "this replacement is not supported"),
            },
            (_, Ok(("lambda", _))) => return Ok(New::Call(n)),
            (Form::Atom(name), _) if self.callee(name).is_some() => return Ok(New::Call(n)),
            _ => return self.plain(n, "a replacement must be a literal or a function"),
        };
        let groups = &self.patterns[i].1.groups;
        let (mut all, mut now) = (Vec::new(), String::new());
        let mut rest = text.chars().peekable();
        while let Some(c) = rest.next() {
            if c != '\\' {
                now.push(c);
                continue;
            }
            let k = match rest.next() {
                Some('n') => {
                    now.push('\n');
                    continue;
                }
                Some('t') => {
                    now.push('\t');
                    continue;
                }
                Some('\\') => {
                    now.push('\\');
                    continue;
                }
                Some(c @ '1'..='9') => {
                    let mut k = c as usize - 48;
                    if let Some(d) = rest.next_if(char::is_ascii_digit) {
                        k = 10 * k + d as usize - 48;
                    }
                    Some(k)
                }
                Some('g') if rest.next() == Some('<') => {
                    let name: String = rest.by_ref().take_while(|c| *c != '>').collect();
                    match name.parse() {
                        Ok(k) => Some(k),
                        Err(_) => group_named(groups, &name),
                    }
                }
                _ => None,
            };
            let Some(k) = k.filter(|k| *k <= groups.len()) else {
                return self.plain(n, "this escape in a replacement is not supported");
            };
            if !now.is_empty() {
                all.push(Ok(std::mem::take(&mut now)));
            }
            all.push(Err(k));
        }
        if !now.is_empty() {
            all.push(Ok(now));
        }
        if self.patterns[i].1.bytes && !text.is_ascii() {
            return self.plain(n, "this replacement is not supported");
        }
        Ok(New::Parts(all))
    }

    // Matches.
    /// The number of a group from a literal number or name.
    fn group_of(&self, i: usize, n: &'a Node<'a>) -> Result<usize> {
        let groups = &self.patterns[i].1.groups;
        let k = match &n.form {
            Form::Text(s) => group_named(groups, s),
            _ => self.constant(n).and_then(|k| usize::try_from(k).ok()),
        };
        match k.filter(|k| *k <= groups.len()) {
            Some(k) => Ok(k),
            None => Err(n
                .span
                .err("E_PATTERN", "no such group, it must be a literal")),
        }
    }
    /// The text of a group, which can be None if a match can go without it.
    fn group(&mut self, m: &Value, k: usize, n: &'a Node<'a>) -> Result<Value> {
        let T::Found(i) = m.t else { unreachable!() };
        let part = self.part_or_empty(m, k, n.span)?;
        if k == 0 || self.patterns[i as usize].1.groups[k - 1].1 {
            return Ok(part);
        }
        let end = self.load_caps(m, 2 * k + 1);
        let tag = self.b.bin(Bin::Ge, I64, end, Src::K(0));
        let c = self.cell_at(n, "group");
        self.merge(c, part.t, "a group", n.span)?;
        // What is not there is zero.
        let (zero, t) = (Src::K(0), T::Opt(c));
        let p = part.p.iter().map(|s| self.pick(tag, *s, zero));
        let mut all = vec![tag];
        all.extend(p.collect::<Vec<_>>());
        Ok(Value { t, p: all })
    }
    fn load_caps(&mut self, m: &Value, k: usize) -> Src {
        let list = Value::new(T::List(self.int_cell), &m.p[..1]);
        self.element(&list, Src::K(k as u64)).p[0]
    }
    pub fn found_at(&mut self, m: &Value, k: &'a Node<'a>, n: &'a Node<'a>) -> Result<Value> {
        let T::Found(i) = m.t else { unreachable!() };
        let k = self.group_of(i as usize, k)?;
        self.group(m, k, n)
    }
    pub fn found_method(
        &mut self,
        m: &Value,
        name: &str,
        args: &[&'a Node<'a>],
        n: &'a Node<'a>,
    ) -> Result<Option<Value>> {
        let T::Found(i) = m.t else { unreachable!() };
        let i = i as usize;
        Ok(Some(match (name, args) {
            ("group", []) => self.group(m, 0, n)?,
            ("group", [k]) => self.found_at(m, k, n)?,
            ("group", all) => {
                let all: Result<Vec<_>> = all.iter().map(|k| self.found_at(m, k, k)).collect();
                self.pack(n, &all?)
            }
            ("groups", []) => {
                let mut all = Vec::new();
                for k in 1..=self.patterns[i].1.groups.len() {
                    all.push(self.group(m, k, n)?);
                }
                self.pack(n, &all)
            }
            ("groupdict", []) => {
                let (k, v) = (self.cell_at(n, "key"), self.cell_at(n, "value"));
                let d = self.empty(T::Dict(k, v, 0), 0);
                let names: Vec<_> = self.patterns[i]
                    .1
                    .groups
                    .iter()
                    .map(|g| g.0.clone())
                    .collect();
                for (k, name) in names.into_iter().enumerate() {
                    if let Some(name) = name {
                        let key = self.literal(&name);
                        let v = self.group(m, k + 1, n)?;
                        self.set_item(&d, &key, &v, n.span)?;
                    }
                }
                d
            }
            ("start" | "end" | "span", [] | [_]) => {
                let k = match args {
                    [k] => self.group_of(i, k)?,
                    _ => 0,
                };
                let [a, b] = [2 * k, 2 * k + 1].map(|k| {
                    let v = self.load_caps(m, k);
                    Value::new(T::Int, &[v])
                });
                // A group without an end has no start either.
                let some = self.b.bin(Bin::Ge, I64, b.p[0], Src::K(0));
                let a = Value::new(T::Int, &[self.pick(some, a.p[0], Src::K(u64::MAX))]);
                match name {
                    "start" => a,
                    "end" => b,
                    _ => self.pack(n, &[a, b]),
                }
            }
            _ => return Ok(None),
        }))
    }
}
fn group_named(groups: &[(Option<String>, bool)], name: &str) -> Option<usize> {
    let i = groups.iter().position(|g| g.0.as_deref() == Some(name))?;
    Some(i + 1)
}
fn value_of<'a>(n: &'a Node<'a>, name: &str) -> &'a Node<'a> {
    match n.call() {
        Ok(("named", [k, v])) if k.is(name) => v,
        _ => n,
    }
}
