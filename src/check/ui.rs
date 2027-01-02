//! Windows, their controls and handlers. Handles stay lexical, and actions
//! run one after the other in the scope of the window.
use super::*;
use crate::memory::lookup;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Choice,
    Meter,
    Art,
    Button,
    Input,
    Display,
}

pub(super) struct Window<'a> {
    /// Whether it came from `app`, and if jobs can report to it.
    advanced: bool,
    receiver: bool,
    ids: Vec<(&'a str, (u16, Kind))>,
}

/// Events that are no control. Controls count from `FIRST`.
const START: u16 = 1;
const TIMER: u16 = 2;
const DROP: u16 = 3;
const RESULT: u16 = 4;
const FIRST: u16 = 100;
const MAX_CONTROLS: usize = 64;

fn text<'a>(node: &'a Node) -> Result<&'a str> {
    match &node.form {
        Form::Text(s) if !s.contains('\0') && !s.starts_with('\u{ffff}') && units(s) <= 1024 => {
            Ok(s)
        }
        _ => Err(node.span.err(
            "E_UI",
            "expected text of at most 1024 UTF-16 units without NUL or a leading U+FFFF",
        )),
    }
}
fn units(s: &str) -> usize {
    s.encode_utf16().count()
}
fn number(n: &Node, low: i128, high: i128) -> Result<()> {
    match n.atom().ok().and_then(int_literal) {
        Some(v) if (low..=high).contains(&v) => Ok(()),
        _ => {
            let text = format!("expected an integer in {low}..={high}");
            Err(n.span.err("E_UI", text))
        }
    }
}
fn shape(n: &Node) -> Result<()> {
    let ("line" | "rect" | "ellipse", [spots @ .., color]) = n.call()? else {
        return Err(n.span.err("E_UI", "expected line, rect or ellipse"));
    };
    if spots.len() != 4 {
        let text = "use (line|rect|ellipse x y a b rgb)";
        return Err(n.span.err("E_UI", text));
    }
    spots.iter().try_for_each(|n| number(n, 0, 65535))?;
    number(color, 0, 0xffffff)
}

impl<'a> Check<'a> {
    pub(super) fn windows(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<()> {
        if self.window.is_some() {
            return Err(span.err("E_UI", "windows cannot nest"));
        }
        self.body.effects |= UI;
        self.body.uses |= SYSTEM;
        if op != "windows" {
            return self.panel(args, span, op == "app");
        }
        if !(1..=16).contains(&args.len()) {
            return Err(span.err("E_UI", "expected 1 to 16 windows"));
        }
        for node in args {
            let ("app" | "window", forms) = node.call()? else {
                return Err(node.span.err("E_UI", "expected app or window"));
            };
            self.panel(forms, node.span, true)?;
        }
        Ok(())
    }

    fn panel(&mut self, args: &'a [Node<'a>], span: Span, advanced: bool) -> Result<()> {
        let [title, forms @ ..] = args else {
            return Err(span.err("E_ARITY", "use (window title controls... handlers...)"));
        };
        // The template has 16-bit offsets. Count what it will hold.
        let mut size = 32 + units(text(title)?);
        let mut nodes = Vec::new();
        for n in forms {
            match n.call() {
                Ok(("column", rows)) if advanced => nodes.extend(rows),
                _ => nodes.push(n),
            }
        }
        let mut ids = Vec::new();
        let mut controls = 0;
        let mut buttons = Vec::new();
        let mut handlers = Vec::new();
        let mut direct = Vec::new();
        let mut tray = false;
        for node in nodes {
            let (op, body) = node.call()?;
            match (op, body) {
                ("on", _) | ("every" | "on_drop" | "on_result", _) if op == "on" || advanced => {
                    handlers.push(node);
                    continue;
                }
                ("size", [w, h]) if advanced => {
                    number(w, 180, 8192)?;
                    number(h, 100, 8192)?;
                    continue;
                }
                ("theme", [name]) if advanced => {
                    if !name.is("dark") && !name.is("light") {
                        let text = "expected dark, light or two RGB colors";
                        return Err(name.span.err("E_UI", text));
                    }
                    continue;
                }
                ("theme", [paper, ink]) if advanced => {
                    number(paper, 0, 0xffffff)?;
                    number(ink, 0, 0xffffff)?;
                    continue;
                }
                ("tray", [tip]) if advanced && !tray => {
                    text(tip)?;
                    tray = true;
                    continue;
                }
                _ => {}
            }
            let row = if op == "row" {
                body
            } else {
                std::slice::from_ref(node)
            };
            if !(1..=4).contains(&row.len()) || usize::from(controls) + row.len() > MAX_CONTROLS {
                return Err(node.span.err(
                    "E_UI",
                    "expected 1 to 4 controls per row and at most 64 per window",
                ));
            }
            for control in row {
                let (kind, values) = control.call()?;
                let id = FIRST + controls;
                controls += 1;
                let bad = |text: String| control.span.err("E_UI", text);
                let invalid = || {
                    bad(match advanced {
                        true => format!("invalid control '{kind}'"),
                        false => "expected (label|input|output|button id text)".into(),
                    })
                };
                let bare = match (kind, values) {
                    ("text", [_]) => true,
                    ("button", [first, _, ..]) => matches!(first.form, Form::Text(_)),
                    _ => false,
                };
                let (name, values) = match values {
                    _ if bare && advanced => (None, values),
                    [name, rest @ ..] => (Some(name.name().map_err(|_| invalid())?), rest),
                    [] => return Err(invalid()),
                };
                let ty = self.control(kind, values, advanced, &invalid)?;
                if ty == Kind::Button {
                    buttons.push((id, control.span));
                    if let [_, actions @ ..] = values
                        && !actions.is_empty()
                    {
                        direct.push((id, None, actions, control.span));
                    }
                }
                if let Some(name) = name {
                    if name == "start" || lookup(&ids, name).is_some() {
                        let text = "duplicate control or reserved name 'start'";
                        return Err(bad(text.into()));
                    }
                    ids.push((name, (id, ty)));
                }
                // A class name has at most 18 units.
                size += 32;
                if let [
                    Node {
                        form: Form::Text(s),
                        ..
                    },
                    ..,
                ] = values
                {
                    size += units(s);
                }
                if size > 32767 {
                    return Err(bad("dialog template exceeds 65534 bytes".into()));
                }
            }
        }
        if controls == 0 {
            return Err(span.err("E_UI", "a window needs at least one control"));
        }
        let mut receiver = false;
        for n in handlers {
            let (op, [id, actions @ ..]) = n.call()? else {
                return Err(n.span.err("E_UI", "expected (on button actions...)"));
            };
            let (target, item) = match op {
                "every" => {
                    number(id, 10, 0x7fff_ffff)?;
                    (TIMER, None)
                }
                "on_drop" => (DROP, Some(id)),
                "on_result" => {
                    self.body.uses |= THREADS;
                    receiver = true;
                    (RESULT, Some(id))
                }
                _ if id.is("start") => (START, None),
                _ => match lookup(&ids, id.name()?) {
                    Some((index, Kind::Button | Kind::Choice)) => (index, None),
                    _ => {
                        let text = "expected button, selectable control or start";
                        return Err(id.span.err("E_UI", text));
                    }
                },
            };
            direct.push((target, item, actions, n.span));
        }
        let loops = std::mem::take(&mut self.loops);
        self.window = Some(Window {
            advanced,
            receiver,
            ids,
        });
        let mut bound = [false; FIRST as usize + MAX_CONTROLS];
        for (target, item, actions, site) in direct {
            if actions.is_empty() || std::mem::replace(&mut bound[usize::from(target)], true) {
                let text = "each handler must be unique and have a body";
                return Err(site.err("E_UI", text));
            }
            self.scopes.push(HashMap::default());
            if let Some(id) = item {
                let local = if target == RESULT {
                    Local::Scalar(U64, false)
                } else {
                    Local::Buf(Buffer::view(Origin::Site(id.span.start)))
                };
                self.bind(id, local)?;
            }
            let found = self.sequence(actions, Some(Ty::Unit))?;
            found.expect(Ty::Unit, site)?;
            self.scopes.pop();
        }
        if let Some((_, span)) = buttons.iter().find(|b| !bound[usize::from(b.0)]) {
            return Err(span.err("E_UI", "button needs an on handler"));
        }
        self.window = None;
        self.loops = loops;
        Ok(())
    }

    fn control(
        &mut self,
        kind: &str,
        values: &'a [Node<'a>],
        advanced: bool,
        bad: &impl Fn() -> crate::syntax::Error,
    ) -> Result<Kind> {
        let simple = matches!(kind, "label" | "input" | "output" | "button");
        if !simple && !advanced {
            return Err(bad());
        }
        Ok(match (kind, values) {
            ("label" | "text" | "input" | "output", [s]) => {
                text(s)?;
                if kind == "input" {
                    Kind::Input
                } else {
                    Kind::Display
                }
            }
            ("button", [s, rest @ ..]) if advanced || rest.is_empty() => {
                text(s)?;
                Kind::Button
            }
            ("meter", [level]) => {
                if !matches!(level.call(), Ok(("sys_cpu" | "sys_ram", []))) {
                    number(level, 0, 100)?;
                }
                Kind::Meter
            }
            ("list" | "tabs" | "tree" | "table", items) if (1..=512).contains(&items.len()) => {
                let mut columns = None;
                for s in items {
                    let n = text(s)?.matches('|').count();
                    if kind == "table" && (n > 31 || *columns.get_or_insert(n) != n) {
                        return Err(bad());
                    }
                }
                Kind::Choice
            }
            ("image", [path]) => {
                text(path)?;
                self.body.effects |= FS;
                Kind::Art
            }
            ("canvas", [_, ..]) => {
                values.iter().try_for_each(shape)?;
                Kind::Art
            }
            _ => return Err(bad()),
        })
    }

    /// Operations on the controls of the window around them.
    pub(super) fn widget(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Ty> {
        let Some(win) = &self.window else {
            let text = format!("'{op}' belongs into a handler of a window");
            return Err(span.err("E_UI", text));
        };
        let bad = || span.err("E_UI", format!("invalid '{op}' or missing app handler"));
        let control = |id: &Node| {
            let found = lookup(&win.ids, id.name()?);
            found.ok_or_else(|| id.span.err("E_UI", "unknown control"))
        };
        match (op, args) {
            ("close", []) => Ok(Ty::Unit),
            ("enable", [id, flag]) => {
                control(id)?;
                self.typed(flag, Ty::Bool)?;
                Ok(Ty::Unit)
            }
            ("show" | "show_hex" | "read_text", [id, value]) => {
                let (_, kind) = control(id)?;
                match (op, kind) {
                    ("read_text", Kind::Input) => {
                        self.bytes(value, true)?;
                        return Ok(U64);
                    }
                    ("show", Kind::Meter) => {
                        self.typed(value, U64)?;
                    }
                    ("show_hex", Kind::Display | Kind::Button) => {
                        if self.bytes(value, false)?.known.is_some_and(|n| n > 128) {
                            let text = "show_hex accepts at most 128 bytes";
                            return Err(value.span.err("E_LENGTH", text));
                        }
                    }
                    ("show", Kind::Display | Kind::Button) => {
                        if matches!(value.form, Form::Text(_)) {
                            text(value)?;
                        } else {
                            let ty = self.scalar(value, None)?;
                            if !ty.integer() && ty != Ty::Bool {
                                let text = "show accepts integers, bools and text literals";
                                return Err(value.span.err("E_TYPE", text));
                            }
                        }
                    }
                    _ => {
                        let text = "read_text needs an input, show needs a label, output or button";
                        return Err(span.err("E_UI", text));
                    }
                }
                Ok(Ty::Unit)
            }
            ("enable" | "show" | "show_hex" | "read_text" | "close", _) => {
                Err(span.err("E_ARITY", "expected a control name and a value"))
            }
            _ if !win.advanced => Err(bad()),
            ("refresh", []) => Ok(Ty::Unit),
            ("sys_cpu" | "sys_ram", []) => Ok(U64),
            ("selection", [id]) => match control(id)? {
                (_, Kind::Choice) => Ok(U64),
                _ => Err(bad()),
            },
            ("open_file" | "save_file", [dst]) => {
                self.bytes(dst, true)?;
                Ok(U64)
            }
            ("start_job", [name, x]) if win.receiver => {
                self.worker(name, Thread::Worker)?;
                self.typed(x, U64)?;
                Ok(Ty::Bool)
            }
            _ => Err(bad()),
        }
    }
}
