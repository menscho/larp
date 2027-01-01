//! Compile a compact Windows DLGTEMPLATE from rows of native controls.
//! Widget handles stay lexical. Actions run synchronously in source scope.
use super::*;
use crate::memory::HashSet;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Choice(u8),
    Meter,
    Art,
    Button,
    Input,
    Display,
}

pub(super) struct Window<'a> {
    pub(super) handle: String,
    pub(super) advanced: bool,
    pub(super) refresh: String,
    pub(super) receiver: bool,
    pub(super) ids: HashMap<&'a str, (u16, Kind)>,
}

pub(super) fn text<'a>(node: &'a Node) -> Result<&'a str> {
    if let Form::Text(s) = &node.form
        && !s.contains('\0')
        && !s.starts_with('\u{ffff}')
        && s.encode_utf16().count() <= 1024
    {
        return Ok(s);
    }
    Err(node.span.err(
        "E_UI",
        "expected text of at most 1024 UTF-16 units without NUL or a leading U+FFFF",
    ))
}

pub(super) fn wide(v: &mut Vec<u16>, s: &str) {
    v.extend(s.encode_utf16());
    v.push(0);
}

pub(super) fn words(v: &[u16]) -> String {
    let mut list = String::new();
    for x in v {
        write!(list, "{x},").unwrap();
    }
    list
}

const WIDTH: u16 = 330;
const GAP: u16 = 6;
const MARGIN: u16 = 12;

impl<'a> Lower<'a> {
    pub(super) fn window(&mut self, args: &'a [Node<'a>], span: Span) -> Result<Value> {
        if self.window.is_some() {
            return Err(span.err("E_UI", "windows cannot nest"));
        }
        let [title, forms @ ..] = args else {
            return Err(span.err("E_ARITY", "use (window title controls... handlers...)"));
        };
        let title = text(title)?;
        self.body.effects |= UI;
        let h = self.id();
        let event = self.id();
        let mut ids = HashMap::default();
        let mut inputs = Vec::new();
        let mut handlers = Vec::new();
        let mut buttons = Vec::new();
        // WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
        // DS_CENTER | DS_MODALFRAME | DS_SETFONT. No menu, default class.
        let mut tpl: Vec<u16> = vec![0x0840 | 0x80, 0x80ca, 0, 0, 0, 0, 0, WIDTH, 0, 0, 0];
        wide(&mut tpl, title);
        tpl.push(10);
        wide(&mut tpl, "Segoe UI");
        let mut y = MARGIN;
        for node in forms {
            let (op, body) = node.call()?;
            if op == "on" {
                handlers.push(node);
                continue;
            }
            let row = if op == "row" {
                body
            } else {
                std::slice::from_ref(node)
            };
            if !(1..=4).contains(&row.len()) || ids.len() + row.len() > 64 {
                return Err(node.span.err(
                    "E_UI",
                    "expected 1 to 4 controls per row and at most 64 per window",
                ));
            }
            let count = row.len() as u16;
            let col = (WIDTH - 2 * MARGIN - GAP * (count - 1)) / count;
            let mut height = 0;
            for (j, control) in row.iter().enumerate() {
                let (kind, [name, caption]) = control.call()? else {
                    return Err(control
                        .span
                        .err("E_UI", "expected (label|input|output|button id text)"));
                };
                let name = name.name()?;
                let id = 100 + ids.len() as u16;
                // Control class atom, extra styles, height in dialog units.
                let (ty, class, style, ht) = match kind {
                    "label" => (Kind::Display, 0x82, 0x0000_4080u32, 12),
                    "input" | "output" => {
                        let (ty, flags) = if kind == "input" {
                            inputs.push(id);
                            (Kind::Input, 0)
                        } else {
                            (Kind::Display, 0x800)
                        };
                        (ty, 0x81, 0x0081_0080 | flags, 18)
                    }
                    "button" => {
                        let default = u32::from(buttons.is_empty());
                        buttons.push((id, control.span));
                        (Kind::Button, 0x80, 0x0001_0000 | default, 20)
                    }
                    _ => {
                        return Err(control.span.err(
                            "E_UI",
                            "unknown control, use label, input, output or button",
                        ));
                    }
                };
                if name == "start" || ids.insert(name, (id, ty)).is_some() {
                    return Err(control
                        .span
                        .err("E_UI", "duplicate control or reserved name 'start'"));
                }
                let x = MARGIN + (j as u16) * (col + GAP);
                let width = if j + 1 == row.len() {
                    WIDTH - MARGIN - x
                } else {
                    col
                };
                height = height.max(ht);
                // Each DLGITEMTEMPLATE is DWORD aligned. All strings are UTF-16.
                if !tpl.len().is_multiple_of(2) {
                    tpl.push(0);
                }
                tpl.extend([
                    style as u16,
                    (style >> 16) as u16 | 0x5000,
                    0,
                    0,
                    x,
                    y,
                    width,
                    ht,
                    id,
                    0xffff,
                    class,
                ]);
                wide(&mut tpl, text(caption)?);
                tpl.push(0);
                if tpl.len() > 32767 {
                    return Err(control
                        .span
                        .err("E_UI", "dialog template exceeds 65534 bytes"));
                }
            }
            y += height + GAP;
        }
        if ids.is_empty() {
            return Err(span.err("E_UI", "a window needs at least one control"));
        }
        tpl[4] = ids.len() as u16;
        tpl[8] = y + MARGIN - GAP;
        if self.emit {
            self.line(format_args!(
                "_Alignas(4) static const uint16_t layout_{h}[] = {{{}}};",
                words(&tpl)
            ));
            self.line(format_args!("void *{h} = l_open(layout_{h});"));
            for id in inputs {
                self.line(format_args!(
                    "SendDlgItemMessageW({h},{id},L_LIMITTEXT,1024,0);"
                ));
            }
            self.line(format_args!(
                "ShowWindow({h},1);\nfor(unsigned {event}=1; {event}; {event}=l_next_event({h})) {{"
            ));
        }
        let old_loops = std::mem::replace(&mut self.loops, 0);
        let old_once = std::mem::replace(&mut self.once, false);
        self.window = Some(Window {
            handle: h.clone(),
            advanced: false,
            refresh: String::new(),
            receiver: false,
            ids,
        });
        let mut bound = HashSet::default();
        for n in handlers {
            let ("on", [id, actions @ ..]) = n.call()? else {
                return Err(n.span.err("E_UI", "expected (on button actions...)"));
            };
            let target = match id.name()? {
                "start" => 1,
                name => match self.window.as_ref().unwrap().ids.get(name) {
                    Some(&(index, Kind::Button)) => index,
                    _ => return Err(id.span.err("E_UI", "expected a button name or start")),
                },
            };
            if actions.is_empty() || !bound.insert(target) {
                return Err(n
                    .span
                    .err("E_UI", "each handler must be unique and have a body"));
            }
            self.line(format_args!("if ({event}=={target}) {{"));
            self.scopes.push(HashMap::default());
            self.sequence(actions, Some(Ty::Unit))?
                .ty
                .expect(Ty::Unit, n.span)?;
            self.scopes.pop();
            self.line("}");
        }
        for (id, span) in buttons {
            if !bound.contains(&id) {
                return Err(span.err("E_UI", "button needs an on handler"));
            }
        }
        self.window = None;
        self.loops = old_loops;
        self.once = old_once;
        self.line(format_args!("}}\nDestroyWindow({h});"));
        Ok(Value::unit())
    }

    pub(super) fn widget(&mut self, op: &str, args: &'a [Node<'a>], span: Span) -> Result<Value> {
        let win = self
            .window
            .as_ref()
            .ok_or_else(|| span.err("E_UI", "control operations require an on handler"))?;
        let h = win.handle.clone();
        if op == "close" && args.is_empty() {
            self.line(format_args!("l_notify({h},0);"));
            return Ok(Value::unit());
        }
        let [id, value] = args else {
            return Err(span.err("E_ARITY", "expected a control name and a value"));
        };
        let &(id, kind) = win
            .ids
            .get(id.name()?)
            .ok_or_else(|| id.span.err("E_UI", "unknown control"))?;
        if op == "read_text" && kind == Kind::Input {
            let b = self.bytes(value, true)?;
            return Ok(self.eval(
                U64,
                format_args!("l_read_text({h},{id},{},{})", b.name, b.len),
            ));
        }
        if kind == Kind::Meter && op == "show" {
            let v = self.typed(value, U64)?;
            self.line(format_args!(
                "SendDlgItemMessageW({h},{id},PBM_SETPOS,{},0);",
                v.code
            ));
            return Ok(Value::unit());
        }
        if !matches!(kind, Kind::Display | Kind::Button) || !matches!(op, "show" | "show_hex") {
            return Err(span.err(
                "E_UI",
                "read_text needs an input, show needs a label, output or button",
            ));
        }
        if op == "show_hex" {
            let b = self.bytes(value, false)?;
            if b.known.is_some_and(|n| n > 128) {
                return Err(value
                    .span
                    .err("E_LENGTH", "show_hex accepts at most 128 bytes"));
            }
            self.line(format_args!("l_show_hex({h},{id},{},{});", b.name, b.len));
        } else if matches!(value.form, Form::Text(_)) {
            let s = text(value)?;
            if self.emit {
                let mut v = vec![];
                wide(&mut v, s);
                let lit = self.id();
                self.line(format_args!(
                    "static const uint16_t {lit}[]={{{}}};\nl_show({h},{id},{lit});",
                    words(&v)
                ));
            }
        } else {
            let v = self.scalar(value, None)?;
            let x = v.code;
            match v.ty {
                Ty::I(_) => self.line(format_args!("l_show_int({h},{id},(uint64_t){x},{x}<0);")),
                Ty::U(_) => self.line(format_args!("l_show_int({h},{id},{x},0);")),
                Ty::Bool => self.line(format_args!("l_show({h},{id},{x}?L\"true\":L\"false\");")),
                _ => {
                    return Err(value
                        .span
                        .err("E_TYPE", "show accepts integers, bools and text literals"));
                }
            }
        }
        Ok(Value::unit())
    }
}
