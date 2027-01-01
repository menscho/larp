//! Multi-window message dispatch. Dialog layouts and static items are
//! serialized by the compiler. Only the active handler borrows user buffers.
use super::services::wide as wstr;
use super::ui::{Kind, Window, text, wide, words};
use super::*;
use crate::memory::HashSet;

fn number(n: &Node, low: u32, high: u32) -> Result<u32> {
    n.atom()
        .ok()
        .and_then(int_literal)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|i| (low..=high).contains(i))
        .ok_or_else(|| {
            n.span
                .err("E_UI", format!("expected an integer in {low}..={high}"))
        })
}
fn shape(n: &Node) -> Result<String> {
    let (op, [x, y, a, b, rgb]) = n.call()? else {
        return Err(n.span.err("E_UI", "use (line|rect|ellipse x y a b rgb)"));
    };
    let k = match op {
        "line" => 1,
        "rect" => 2,
        "ellipse" => 3,
        _ => return Err(n.span.err("E_UI", "expected line, rect or ellipse")),
    };
    Ok(format!(
        "{{{k},{},{},{},{},{}}},",
        number(x, 0, 65535)?,
        number(y, 0, 65535)?,
        number(a, 0, 65535)?,
        number(b, 0, 65535)?,
        number(rgb, 0, 0xffffff)?
    ))
}
struct Panel {
    h: String,
    actions: String,
}
impl<'a> Lower<'a> {
    pub(super) fn desktop(
        &mut self,
        group: bool,
        args: &'a [Node<'a>],
        span: Span,
    ) -> Result<Value> {
        if self.window.is_some() {
            return Err(span.err("E_UI", "windows cannot nest"));
        }
        self.body.effects |= UI;
        self.body.features |= DESKTOP;
        let mut panels = Vec::new();
        let event = self.id();
        self.line("l_common();");
        if group {
            if !(1..=16).contains(&args.len()) {
                return Err(span.err("E_UI", "expected 1 to 16 windows"));
            }
            for node in args {
                let ("app" | "window", forms) = node.call()? else {
                    return Err(node.span.err("E_UI", "expected app or window"));
                };
                panels.push(self.panel(forms, node.span, &event)?);
            }
        } else {
            panels.push(self.panel(args, span, &event)?);
        }
        if self.emit {
            let count = panels.len();
            let list = self.id();
            let target = self.id();
            let left = self.id();
            let handles = panels
                .iter()
                .map(|p| p.h.as_str())
                .collect::<Vec<_>>()
                .join(",");
            self.line(format_args!(
                "HWND {list}[]={{{handles}}};unsigned {event};int {left}={count};"
            ));
            for p in &panels {
                self.line(format_args!("l_notify({},1);ShowWindow({},1);", p.h, p.h));
            }
            self.line(format_args!("while({left}){{HWND {target}=l_next_any({list},{count},&{event});if(!{target})break;"));
            for (i, p) in panels.iter().enumerate() {
                let h = &p.h;
                self.line(format_args!("if({target}=={h}){{if(!{event}){{l_dispose({h});DestroyWindow({h});{h}=0;{list}[{i}]=0;--{left};continue;}}\n{}}}",p.actions));
            }
            self.line("}");
            for p in panels {
                self.line(format_args!(
                    "if({0}){{l_dispose({0});DestroyWindow({0});}}",
                    p.h
                ));
            }
        }
        Ok(Value::unit())
    }

    fn panel(&mut self, args: &'a [Node<'a>], span: Span, event: &str) -> Result<Panel> {
        let [title, forms @ ..] = args else {
            return Err(span.err("E_UI", "missing app title"));
        };
        let h = self.id();
        let mut tpl: Vec<u16> = vec![0x08c0, 0x80cf, 0, 0, 0, 0, 0, 330, 0, 0, 0];
        wide(&mut tpl, text(title)?);
        tpl.push(10);
        wide(&mut tpl, "Segoe UI");
        let mut nodes = Vec::new();
        for n in forms {
            if let Ok(("column", rows)) = n.call() {
                nodes.extend(rows);
            } else {
                nodes.push(n);
            }
        }
        let mut ids = HashMap::default();
        let mut y = 10u16;
        let mut controls = 0u16;
        let mut buttons = Vec::new();
        let mut handlers = Vec::new();
        let mut direct = Vec::new();
        let (mut width, mut height, mut colors) = (0, 0, None);
        let (mut setup, mut refresh) = (String::new(), String::new());
        let mut tray = false;
        for node in nodes {
            let (op, body) = node.call()?;
            match (op, body) {
                ("size", [w, z]) => {
                    width = number(w, 180, 8192)?;
                    height = number(z, 100, 8192)?;
                    continue;
                }
                ("theme", [t]) => {
                    colors = Some(match t.atom()? {
                        "dark" => (0x17202b, 0xf5f8ff),
                        "light" => (0xffffff, 0x18202d),
                        _ => {
                            return Err(t
                                .span
                                .err("E_UI", "expected dark, light or two RGB colors"));
                        }
                    });
                    continue;
                }
                ("theme", [bg, fg]) => {
                    colors = Some((number(bg, 0, 0xffffff)?, number(fg, 0, 0xffffff)?));
                    continue;
                }
                ("tray", [s]) if !tray => {
                    tray = true;
                    writeln!(setup, "l_tray({h},{});", wstr(text(s)?)).unwrap();
                    continue;
                }
                ("on" | "every" | "on_drop" | "on_result", _) => {
                    handlers.push(node);
                    continue;
                }
                _ => (),
            }
            let row = if op == "row" {
                body
            } else {
                std::slice::from_ref(node)
            };
            if !(1..=4).contains(&row.len()) || controls as usize + row.len() > 64 {
                return Err(node.span.err("E_UI", "up to 64 controls and 4 columns"));
            }
            let col = 316 / row.len() as u16;
            let mut tall = 0;
            for (j, control) in row.iter().enumerate() {
                let (kind, values) = control.call()?;
                let id = 100 + controls;
                controls += 1;
                let bad = || control.span.err("E_UI", format!("invalid {kind} control"));
                let (name, values) = match (kind, values) {
                    ("text", [_])
                    | (
                        "button",
                        [
                            Node {
                                form: Form::Text(_),
                                ..
                            },
                            _,
                            ..,
                        ],
                    ) => (None, values),
                    (_, [id, tail @ ..]) => (Some(id.name()?), tail),
                    _ => return Err(bad()),
                };
                let mut caption = "";
                let mut custom = "";
                let (ty, class, style, ht) = match (kind, values) {
                    ("label" | "text", [s]) => {
                        caption = text(s)?;
                        (Kind::Display, 0x82, 0x4080u32, 14)
                    }
                    ("input" | "output", [s]) => {
                        caption = text(s)?;
                        if kind == "input" {
                            writeln!(setup, "SendDlgItemMessageW({h},{id},L_LIMITTEXT,1024,0);")
                                .unwrap();
                            (Kind::Input, 0x81, 0x00810080, 18)
                        } else {
                            (Kind::Display, 0x81, 0x00810880, 18)
                        }
                    }
                    ("button", [s, rest @ ..]) => {
                        caption = text(s)?;
                        if !rest.is_empty() {
                            direct.push((id, rest, control.span));
                        }
                        buttons.push((id, control.span));
                        (Kind::Button, 0x80, 0x10000, 20)
                    }
                    ("meter", [expr]) => {
                        custom = "msctls_progress32";
                        let src = match expr.call() {
                            Ok(("sys_cpu", [])) => "l_cpu()".into(),
                            Ok(("sys_ram", [])) => "l_ram()".into(),
                            _ => number(expr, 0, 100)?.to_string(),
                        };
                        writeln!(refresh, "SendDlgItemMessageW({h},{id},PBM_SETPOS,{src},0);")
                            .unwrap();
                        (Kind::Meter, 0, 0, 13)
                    }
                    ("list" | "tabs" | "tree" | "table", items) => {
                        let (k, c, s, ht) = match kind {
                            "list" => (0, "LISTBOX", 0x00a10101, 64),
                            "tabs" => (1, "SysTabControl32", 0x10000, 20),
                            "tree" => (2, "SysTreeView32", 0x00810007, 66),
                            _ => (3, "SysListView32", 0x00810005, 68),
                        };
                        custom = c;
                        if items.is_empty() || items.len() > 512 {
                            return Err(bad());
                        }
                        let mut cols = 0;
                        for (i, s) in items.iter().enumerate() {
                            let item = text(s)?;
                            let parts = if k == 3 {
                                item.split('|').collect::<Vec<_>>()
                            } else {
                                vec![item]
                            };
                            if i == 0 {
                                cols = parts.len();
                            }
                            if parts.len() != cols || cols > 32 {
                                return Err(bad());
                            }
                            for (col, cell) in parts.iter().enumerate() {
                                writeln!(setup, "l_item({h},{id},{k},{i},{col},{});", wstr(cell))
                                    .unwrap();
                            }
                        }
                        (Kind::Choice(k), 0, s, ht)
                    }
                    ("image", [path]) => {
                        self.body.effects |= FS;
                        writeln!(setup, "l_bitmap({h},{id},{});", wstr(text(path)?)).unwrap();
                        (Kind::Art, 0x82, 0x20e, 70)
                    }
                    ("canvas", shapes) if !shapes.is_empty() => {
                        self.body.features |= GPU;
                        write!(setup, "static const l_shape shapes_{h}_{id}[]={{").unwrap();
                        for n in shapes {
                            setup.push_str(&shape(n)?);
                        }
                        writeln!(setup, "{{0}}}};l_canvas({h},{id},shapes_{h}_{id});").unwrap();
                        (Kind::Art, 0x82, 0, 72)
                    }
                    _ => return Err(bad()),
                };
                if let Some(key) = name
                    && (key == "start" || ids.insert(key, (id, ty)).is_some())
                {
                    return Err(bad());
                }
                if !tpl.len().is_multiple_of(2) {
                    tpl.push(0);
                }
                tpl.extend([
                    style as u16,
                    (style >> 16) as u16 | 0x5000,
                    0,
                    0,
                    10 + j as u16 * col,
                    y,
                    col - 6,
                    ht,
                    id,
                ]);
                if custom.is_empty() {
                    tpl.extend([0xffff, class]);
                } else {
                    wide(&mut tpl, custom);
                }
                wide(&mut tpl, caption);
                tpl.push(0);
                if tpl.len() > 32767 {
                    return Err(bad());
                }
                tall = tall.max(ht);
            }
            y += tall + 6;
        }
        if controls == 0 {
            return Err(span.err("E_UI", "app requires controls"));
        }
        tpl[4] = controls;
        tpl[8] = y + 4;
        let (paper, ink) = colors.unwrap_or_default();
        if self.emit {
            self.line(format_args!("_Alignas(4) static const uint16_t layout_{h}[]={{{}}};HWND {h}=l_open(layout_{h});",words(&tpl)));
            self.line(format_args!(
                "l_prepare({h},{controls},{width},{height},{},{paper},{ink});\n{setup}{refresh}",
                u8::from(colors.is_some())
            ));
        }
        let mut inputs = HashMap::default();
        for n in handlers {
            let (op, [id, actions @ ..]) = n.call()? else {
                return Err(n.span.err("E_UI", "expected handler and actions"));
            };
            let target = match op {
                "every" => {
                    let ms = number(id, 10, 0x7fffffff)?;
                    self.line(format_args!(
                        "if(!SetTimer({h},17,{ms},0)) L_TRAP(\"R_UI\");"
                    ));
                    2
                }
                "on_drop" => {
                    self.line(format_args!("DragAcceptFiles({h},1);"));
                    inputs.insert(3, id);
                    3
                }
                "on_result" => {
                    self.body.features |= THREADS;
                    inputs.insert(4, id);
                    4
                }
                _ if id.is("start") => 1,
                _ => match ids.get(id.name()?) {
                    Some(&(index, Kind::Button | Kind::Choice(_))) => index,
                    _ => {
                        return Err(id
                            .span
                            .err("E_UI", "expected button, selectable control or start"));
                    }
                },
            };
            direct.push((target, actions, n.span));
        }
        let old_loops = std::mem::replace(&mut self.loops, 0);
        let once = std::mem::replace(&mut self.once, false);
        self.window = Some(Window {
            handle: h.clone(),
            ids,
            advanced: true,
            refresh,
            receiver: inputs.contains_key(&4),
        });
        let mut bound = HashSet::default();
        let start = self.body.code.len();
        for (target, actions, site) in direct {
            if actions.is_empty() || !bound.insert(target) {
                return Err(site.err("E_UI", "duplicate or empty handler"));
            }
            self.line(format_args!("if({event}=={target}){{"));
            self.scopes.push(HashMap::default());
            if let Some(id) = inputs.get(&target) {
                let item = if target == 4 {
                    Local::Scalar(self.eval(U64, format_args!("l_receive({h})")), false)
                } else {
                    Local::Buf(Rc::new(Buffer {
                        root: Origin::Site(id.span.start),
                        name: format!("l_ctx({h})->drop"),
                        len: format!("((uint64_t)l_ctx({h})->bytes)"),
                        known: None,
                        ty: Ty::U(8),
                        writable: false,
                        bit: None,
                    }))
                };
                self.bind(id, item)?;
            }
            self.sequence(actions, Some(Ty::Unit))?
                .ty
                .expect(Ty::Unit, site)?;
            self.scopes.pop();
            self.line("}");
        }
        for (id, loc) in buttons {
            if !bound.contains(&id) {
                return Err(loc.err("E_UI", "button needs an action"));
            }
        }
        self.window = None;
        self.loops = old_loops;
        self.once = once;
        Ok(Panel {
            h,
            actions: self.body.code.split_off(start),
        })
    }

    pub(super) fn desktop_op(
        &mut self,
        op: &str,
        args: &'a [Node<'a>],
        span: Span,
    ) -> Result<Value> {
        let bad = || span.err("E_UI", format!("invalid '{op}' or missing app handler"));
        let win = self
            .window
            .as_ref()
            .filter(|w| w.advanced)
            .ok_or_else(bad)?;
        let h = win.handle.clone();
        match (op, args) {
            ("refresh", []) => {
                let code = win.refresh.clone();
                self.line(code);
                Ok(Value::unit())
            }
            ("sys_cpu" | "sys_ram", []) => Ok(self.eval(
                U64,
                if op == "sys_cpu" {
                    "l_cpu()"
                } else {
                    "l_ram()"
                },
            )),
            ("selection", [id]) => {
                let Some(&(i, Kind::Choice(k))) = win.ids.get(id.name()?) else {
                    return Err(bad());
                };
                Ok(self.eval(U64, format_args!("l_selection({h},{i},{k})")))
            }
            ("open_file" | "save_file", [dst]) => {
                let b = self.bytes(dst, true)?;
                Ok(self.eval(
                    U64,
                    format_args!(
                        "l_picker({h},{},{},{})",
                        u8::from(op == "save_file"),
                        b.name,
                        b.len
                    ),
                ))
            }
            ("start_job", [name, x]) if win.receiver => {
                let j = self.worker(name)?;
                let v = self.typed(x, U64)?;
                Ok(self.eval(Ty::Bool, format_args!("l_launch({h},f{j},{})", v.code)))
            }
            _ => Err(bad()),
        }
    }
}
