//! Serialize checked dialog templates. Each handler runs inline in the
//! lexical scope of its window, after the message pump returns.
use super::system::Sys;
use super::*;
use crate::memory::lookup;
use Src::K;

type Nodes<'a> = &'a [Node<'a>];
type Action<'a> = (u64, Option<&'a Node<'a>>, Nodes<'a>);

pub(super) struct Panel<'a> {
    h: Src,
    ids: Vec<(&'a str, (u64, &'a str))>,
    meters: Vec<(Src, &'a Node<'a>)>,
}

fn string<'a>(n: &'a Node) -> &'a str {
    let Form::Text(s) = &n.form else {
        unreachable!()
    };
    s
}
#[inline(never)]
fn number(n: &Node) -> u64 {
    int_literal(n.atom().unwrap()).unwrap() as u64
}
#[inline(never)]
fn wide(v: &mut Vec<u16>, s: &str) {
    v.extend(s.encode_utf16().chain([0]));
}
fn choice(kind: &str) -> u64 {
    match kind {
        "list" => 0,
        "tabs" => 1,
        "tree" => 2,
        _ => 3,
    }
}

impl<'a> Builder<'a> {
    #[inline(never)]
    fn ui(&mut self, f: Sys, args: &[Src]) {
        self.host(Host::Sys(f), args, []);
    }
    fn aligned(&mut self, bytes: &[u8]) -> Src {
        self.m.data.resize(self.m.data.len().next_multiple_of(4), 0);
        self.text(bytes).base
    }
    fn shapes(&mut self, nodes: Nodes<'a>) -> Src {
        let mut words = Vec::new();
        for n in nodes {
            let (op, args) = n.call().unwrap();
            words.push(match op {
                "line" => 1,
                "rect" => 2,
                _ => 3,
            });
            words.extend(args[..4].iter().map(|n| (number(n) as f32).to_bits()));
            words.push(number(&args[4]) as u32);
        }
        words.extend([0; 6]);
        self.aligned(
            &words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>(),
        )
    }
    fn refresh(&mut self, h: Src, meters: &[(Src, &Node)]) {
        for &(id, n) in meters {
            let value = match n.call() {
                Ok(("sys_cpu", _)) => self.host(Host::Sys(Sys::Cpu), &[], [U64])[0],
                Ok(("sys_ram", _)) => self.host(Host::Sys(Sys::Ram), &[], [U64])[0],
                _ => K(number(n)),
            };
            self.ui(Sys::Meter, &[h, id, value]);
        }
    }

    fn panel(&mut self, args: Nodes<'a>, advanced: bool) -> (Panel<'a>, Vec<Action<'a>>) {
        let (title, forms) = args.split_first().unwrap();
        let mut tpl: Vec<u16> = vec![
            0x08c0,
            if advanced { 0x80cf } else { 0x80ca },
            0,
            0,
            0,
            0,
            0,
            330,
            0,
            0,
            0,
        ];
        wide(&mut tpl, string(title));
        tpl.push(10);
        wide(&mut tpl, "Segoe UI");
        let mut ids = Vec::new();
        let mut actions = Vec::new();
        let mut handlers = Vec::new();
        let mut setup = Vec::new();
        let mut meters = Vec::new();
        let (mut width, mut height, mut colors) = (0, 0, None);
        let mut buttons = false;
        let mut y = if advanced { 10 } else { 12 };
        let mut nodes = Vec::new();
        for n in forms {
            if let Ok(("column", rows)) = n.call() {
                nodes.extend(rows)
            } else {
                nodes.push(n)
            }
        }
        for node in nodes {
            let (op, body) = node.call().unwrap();
            match (op, body) {
                ("size", [w, z]) => {
                    width = number(w);
                    height = number(z);
                    continue;
                }
                ("theme", [t]) => {
                    colors = Some(if t.is("dark") {
                        (0x17202b, 0xf5f8ff)
                    } else {
                        (0xffffff, 0x18202d)
                    });
                    continue;
                }
                ("theme", [a, b]) => {
                    colors = Some((number(a), number(b)));
                    continue;
                }
                ("tray", _) => {
                    setup.push((op, K(0), body));
                    continue;
                }
                ("on" | "every" | "on_drop" | "on_result", _) => {
                    handlers.push((op, body));
                    continue;
                }
                _ => {}
            }
            let row = if op == "row" {
                body
            } else {
                std::slice::from_ref(node)
            };
            let count = row.len() as u16;
            let col = if advanced { 316 / count } else { 312 / count };
            let mut tall = 0;
            for (j, control) in row.iter().enumerate() {
                let (kind, values) = control.call().unwrap();
                let id = 100 + tpl[4];
                tpl[4] += 1;
                let values = if matches!(values[0].form, Form::Text(_)) {
                    values
                } else {
                    ids.push((values[0].name().unwrap(), (u64::from(id), kind)));
                    &values[1..]
                };
                let k = K(id.into());
                let mut caption = "";
                let mut custom = "";
                let (class, style, ht) = match kind {
                    "label" | "text" => {
                        caption = string(&values[0]);
                        (0x82, 0x4080u32, if advanced { 14 } else { 12 })
                    }
                    "input" | "output" => {
                        caption = string(&values[0]);
                        if kind == "input" {
                            setup.push((kind, k, values));
                        }
                        (0x81, if kind == "input" { 0x810080 } else { 0x810880 }, 18)
                    }
                    "button" => {
                        caption = string(&values[0]);
                        if values.len() > 1 {
                            actions.push((id.into(), None, &values[1..]));
                        }
                        let default = !advanced && !buttons;
                        buttons = true;
                        (0x80, 0x10000 | u32::from(default), 20)
                    }
                    "meter" => {
                        custom = "msctls_progress32";
                        meters.push((k, &values[0]));
                        (0, 0, 13)
                    }
                    "image" => {
                        setup.push((kind, k, values));
                        (0x82, 0x20e, 70)
                    }
                    "canvas" => {
                        setup.push((kind, k, values));
                        (0x82, 0, 72)
                    }
                    _ => {
                        setup.push((kind, k, values));
                        let (name, s, ht) = match kind {
                            "list" => ("LISTBOX", 0xa10101, 64),
                            "tabs" => ("SysTabControl32", 0x10000, 20),
                            "tree" => ("SysTreeView32", 0x810007, 66),
                            _ => ("SysListView32", 0x810005, 68),
                        };
                        custom = name;
                        (0, s, ht)
                    }
                };
                let x = if advanced { 10 } else { 12 } + j as u16 * col;
                let w = if !advanced && j + 1 == row.len() {
                    318 - x
                } else {
                    col - 6
                };
                tpl.resize(tpl.len().next_multiple_of(2), 0);
                tpl.extend([
                    style as u16,
                    (style >> 16) as u16 | 0x5000,
                    0,
                    0,
                    x,
                    y,
                    w,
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
                tall = tall.max(ht);
            }
            y += tall + 6;
        }
        tpl[8] = y + if advanced { 4 } else { 6 };
        let layout = self.aligned(
            &tpl.into_iter()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        let [h] = if advanced {
            let (bg, fg) = colors.unwrap_or_default();
            self.host(
                Host::Sys(Sys::App),
                &[
                    layout,
                    K(width),
                    K(height),
                    K(colors.is_some().into()),
                    K(bg),
                    K(fg),
                ],
                [U64],
            )
        } else {
            self.host(Host::Sys(Sys::Window), &[layout], [U64])
        };
        for (kind, id, values) in setup {
            match kind {
                "input" => self.ui(Sys::Limit, &[h, id]),
                "tray" => {
                    let s = self.wide(string(&values[0]));
                    self.ui(Sys::Tray, &[h, s]);
                }
                "image" => {
                    let s = self.wide(string(&values[0]));
                    self.ui(Sys::Bitmap, &[h, id, s]);
                }
                "canvas" => {
                    let s = self.shapes(values);
                    self.ui(Sys::Canvas, &[h, id, s]);
                }
                _ => {
                    for (i, v) in values.iter().enumerate() {
                        let s = string(v);
                        let cells: Vec<_> = if kind == "table" {
                            s.split('|').collect()
                        } else {
                            vec![s]
                        };
                        for (col, cell) in cells.into_iter().enumerate() {
                            let text = self.wide(cell);
                            self.ui(
                                Sys::Item,
                                &[h, id, K(choice(kind)), K(i as u64), K(col as u64), text],
                            );
                        }
                    }
                }
            }
        }
        self.refresh(h, &meters);
        for (op, body) in handlers {
            let (id, tail) = body.split_first().unwrap();
            let target = match op {
                "every" => {
                    self.ui(Sys::Timer, &[h, K(number(id))]);
                    2
                }
                "on_drop" => {
                    self.ui(Sys::Accept, &[h]);
                    3
                }
                "on_result" => 4,
                _ if id.is("start") => 1,
                _ => lookup(&ids, id.name().unwrap()).unwrap().0,
            };
            actions.push((target, matches!(target, 3 | 4).then_some(id), tail));
        }
        (Panel { h, ids, meters }, actions)
    }

    pub(super) fn windows(&mut self, op: &str, args: Nodes<'a>, n: &Node) -> R<Val> {
        let advanced = op != "window";
        if advanced {
            self.ui(Sys::Common, &[]);
        }
        let mut panels = Vec::new();
        if op == "windows" {
            for panel in args {
                let Ok((_, body)) = panel.call() else {
                    return self.no(op, n);
                };
                panels.push(self.panel(body, true));
            }
        } else {
            panels.push(self.panel(args, advanced));
        }
        let first = panels[0].0.h;
        let (again, done) = (self.label(), self.label());
        let event = if advanced {
            self.ui(Sys::Start, &[]);
            self.mark(again);
            let [event] = self.host(Host::Sys(Sys::Event), &[], [U64]);
            self.branch(Bin::Eq, U64, event, K(0), true, done);
            event
        } else {
            self.ui(Sys::Visible, &[first]);
            let event = self.reg(U64);
            self.set(event, K(1));
            self.mark(again);
            Src::R(event)
        };
        let once = std::mem::replace(&mut self.once, false);
        for (i, (panel, actions)) in panels.into_iter().enumerate() {
            let h = panel.h;
            self.panel = Some(panel);
            for (target, id, body) in actions {
                let skip = self.label();
                self.branch(
                    Bin::Ne,
                    U64,
                    event,
                    K(((i as u64) << 32) | target),
                    true,
                    skip,
                );
                self.scopes.push(HashMap::default());
                if let Some(id) = id {
                    let local = if target == 4 {
                        let v = self.service(Sys::Receive, &[h], U64)?;
                        Local::Val(v, false)
                    } else {
                        let [base] = self.host(Host::Sys(Sys::Drop), &[h], [U64]);
                        let [len] = self.host(Host::Sys(Sys::Bytes), &[h], [U64]);
                        Local::Buf(View {
                            ty: Ty::U(8),
                            base,
                            len,
                        })
                    };
                    self.bind(id, local)?;
                }
                self.sequence(body, Some(Ty::Unit))?;
                self.scopes.pop();
                self.mark(skip);
            }
            self.panel = None;
        }
        self.once = once;
        if advanced {
            self.jump(again);
        } else if let Src::R(d) = event {
            let [next] = self.host(Host::Sys(Sys::Next), &[first], [U64]);
            self.set(d, next);
            self.branch(Bin::Ne, U64, event, K(0), true, again);
            self.ui(Sys::Destroy, &[first]);
        }
        self.mark(done);
        Ok(Val::unit())
    }

    pub(super) fn widget(&mut self, op: &str, args: Nodes<'a>, n: &Node) -> R<Val> {
        let Some(panel) = &self.panel else {
            return self.no(op, n);
        };
        let h = panel.h;
        match (op, args) {
            ("close", []) => self.ui(Sys::Close, &[h]),
            ("enable", [id, flag]) => {
                let (i, _) = lookup(&panel.ids, id.name().unwrap()).unwrap();
                let enabled = self.typed(flag, Ty::Bool)?.one;
                self.ui(Sys::Enable, &[h, K(i), enabled]);
            }
            ("refresh", []) => self.refresh(h, &panel.meters.clone()),
            ("sys_cpu", []) => return self.service(Sys::Cpu, &[], U64),
            ("sys_ram", []) => return self.service(Sys::Ram, &[], U64),
            ("open_file" | "save_file", [dst]) => {
                let b = self.buffer(dst)?;
                return self.service(
                    Sys::Picker,
                    &[h, K((op == "save_file").into()), b.base, b.len],
                    U64,
                );
            }
            ("start_job", [name, x]) => {
                let f = self.worker(name)?;
                let v = self.word(x)?;
                return self.service(Sys::Launch, &[f, h, v], Ty::Bool);
            }
            ("selection", [id]) => {
                let (i, kind) = lookup(&panel.ids, id.name().unwrap()).unwrap();
                return self.service(Sys::Selection, &[h, K(i), K(choice(kind))], U64);
            }
            ("show" | "show_hex" | "read_text", [id, value]) => {
                let (i, kind) = lookup(&panel.ids, id.name().unwrap()).unwrap();
                let id = K(i);
                if op == "read_text" {
                    let b = self.buffer(value)?;
                    return self.service(Sys::Text, &[h, id, b.base, b.len], U64);
                } else if op == "show_hex" {
                    let b = self.buffer(value)?;
                    self.ui(Sys::Hex, &[h, id, b.base, b.len]);
                } else if kind == "meter" {
                    let v = self.word(value)?;
                    self.ui(Sys::Meter, &[h, id, v]);
                } else if let Form::Text(s) = &value.form {
                    let p = self.wide(s);
                    self.ui(Sys::Show, &[h, id, p]);
                } else {
                    let v = self.expr(value, None)?;
                    if v.ty == Ty::Bool {
                        self.ui(Sys::Bool, &[h, id, v.one]);
                    } else {
                        self.ui(
                            Sys::Int,
                            &[h, id, v.one, K(matches!(v.ty, Ty::I(_)).into())],
                        );
                    }
                }
            }
            _ => return self.no(op, n),
        }
        Ok(Val::unit())
    }
}
