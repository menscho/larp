//! A small static linker for x64 and ARM64 COFF objects. It keeps what the entry point
//! reaches and writes a PE image, or places the same layout in memory. An
//! object it does not fully understand is an error, and the caller falls back.
use crate::memory::HashMap;

pub struct Section<'a> {
    pub flags: u32,
    pub data: std::borrow::Cow<'a, [u8]>,
    /// Larger than the data for zero-filled storage.
    pub size: u32,
    pub align: u32,
    pub relocs: Vec<Reloc>,
    pdata: bool,
}
#[derive(Clone, Copy)]
pub struct Reloc {
    pub at: u32,
    pub symbol: u32,
    pub kind: u16,
}
pub struct Symbol<'a> {
    pub name: &'a str,
    /// Index of the defining section, or none for an external symbol.
    pub section: Option<u32>,
    pub value: u32,
    pub public: bool,
}
#[derive(Default)]
pub struct Object<'a> {
    pub sections: Vec<Section<'a>>,
    pub symbols: Vec<Symbol<'a>>,
}

const CODE: u32 = 0x20;
const ZERO: u32 = 0x80;
const SKIP: u32 = 0x800 | 0x200 | 0x0200_0000;
const WRITE: u32 = 0x8000_0000;
pub const TEXT: u32 = 0x6000_0020;
pub const RDATA: u32 = 0x4000_0040;
pub const BSS: u32 = 0xc000_0080;
pub const REL32: u16 = 4;

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn put(b: &mut [u8], i: usize, v: u32) {
    b[i..i + 4].copy_from_slice(&v.to_le_bytes());
}

impl<'a> Section<'a> {
    pub fn new(flags: u32, data: impl Into<std::borrow::Cow<'a, [u8]>>, align: u32) -> Self {
        let data = data.into();
        Self {
            flags,
            size: data.len() as u32,
            data,
            align,
            relocs: Vec::new(),
            pdata: false,
        }
    }
}

impl<'a> Object<'a> {
    /// Resolve the host's I/O calls before marking reachable sections.
    pub fn io(&mut self, buffered: bool, threads: bool) {
        // Short runtime functions have no alignment requirement on x64.
        // Leave the loop alignment of the larger kernels intact.
        for section in &mut self.sections {
            if section.flags & CODE != 0 && section.size < 192 {
                section.align = 1;
            }
        }
        for s in &mut self.symbols {
            s.name = match (s.name, buffered) {
                ("io_flush", true) => "io_drain",
                ("io_flush", false) => "io_idle",
                ("io_write", true) => "io_line",
                ("io_put", true) => "io_piece",
                ("io_write" | "io_put", false) => "io_raw",
                ("io_trap", _) if threads => "part_trap",
                ("io_trap", _) => "host_trap",
                _ => continue,
            };
        }
    }

    /// The generated entry starts with sub rsp, imm8 and never returns.
    pub fn entry(&mut self, end: u32, frame: u8) {
        let start = self.symbols.len() as u32;
        for (name, section) in [("start", 0), ("", self.sections.len() as u32)] {
            self.symbols.push(Symbol {
                name,
                section: Some(section),
                value: 0,
                public: name == "start",
            });
        }
        let info = vec![1, 4, 1, 0, 4, (frame / 8 - 1) << 4 | 2, 0, 0];
        self.sections.push(Section::new(RDATA, info, 4));
        let mut row = vec![0; 12];
        put(&mut row, 4, end);
        let mut table = Section::new(RDATA, row, 4);
        table.pdata = true;
        for (at, symbol) in [(0, start), (4, start), (8, start + 1)] {
            table.relocs.push(Reloc {
                at,
                symbol,
                kind: 3,
            });
        }
        self.sections.push(table);
    }

    pub fn parse(b: &'a [u8]) -> Option<Self> {
        if !matches!(u16_at(b, 0)?, 0x8664 | 0xaa64) {
            return None;
        }
        let (count, table, symbols) = (u16_at(b, 2)?, u32_at(b, 8)? as usize, u32_at(b, 12)?);
        let strings = b.get(table + 18 * symbols as usize..)?;
        let long = |at: usize| {
            let rest = strings.get(at..)?;
            std::str::from_utf8(&rest[..rest.iter().position(|c| *c == 0)?]).ok()
        };
        let short = |s: &'a [u8]| {
            let n = s.iter().position(|c| *c == 0).unwrap_or(s.len());
            std::str::from_utf8(&s[..n]).ok()
        };
        let mut o = Self::default();
        for i in 0..usize::from(count) {
            let h = b.get(20 + 40 * i..60 + 40 * i)?;
            let name = short(&h[..8])?;
            let name = match name.strip_prefix('/') {
                Some(at) => long(at.parse().ok()?)?,
                None => name,
            };
            let flags = u32_at(h, 36)?;
            let (size, at) = (u32_at(h, 16)?, u32_at(h, 20)? as usize);
            let data = if flags & ZERO != 0 {
                &[][..]
            } else {
                b.get(at..at + size as usize)?
            };
            let shift = (flags >> 20) & 15;
            let mut relocs = Vec::new();
            let (first, n) = (u32_at(h, 24)? as usize, usize::from(u16_at(h, 32)?));
            if flags & 0x0100_0000 != 0 {
                return None;
            }
            for r in b.get(first..first + 10 * n)?.as_chunks::<10>().0 {
                relocs.push(Reloc {
                    at: u32_at(r, 0)?,
                    symbol: u32_at(r, 4)?,
                    kind: u16_at(r, 8)?,
                });
            }
            let known = [".text", ".rdata", ".data", ".bss", ".pdata", ".xdata"];
            let base = name.split('$').next()?;
            if flags & SKIP == 0 && size != 0 && !known.contains(&base) {
                return None;
            }
            o.sections.push(Section {
                flags,
                data: data.into(),
                size,
                align: if shift == 0 { 1 } else { 1 << (shift - 1) },
                relocs,
                pdata: base == ".pdata",
            });
        }
        let mut i = 0;
        while i < symbols as usize {
            let s = b.get(table + 18 * i..table + 18 * (i + 1))?;
            let name = if s[..4] == [0; 4] {
                long(u32_at(s, 4)? as usize)?
            } else {
                short(&s[..8])?
            };
            let section = u16_at(s, 12)? as i16;
            let (class, extra) = (s[16], usize::from(s[17]));
            // Common blocks, weak externals and absolute references are unused here.
            if class == 105 || (section == 0 && u32_at(s, 8)? != 0) {
                return None;
            }
            for k in 0..=extra {
                o.symbols.push(Symbol {
                    name: if k == 0 { name } else { "" },
                    section: (section > 0 && k == 0).then(|| section as u32 - 1),
                    value: u32_at(s, 8)?,
                    public: class == 2 && k == 0,
                });
            }
            i += 1 + extra;
        }
        Some(o)
    }
}

/// Which library provides an imported function. Declared ones name it.
fn library(name: &str) -> Option<&str> {
    if let Some((dll, _)) = name.split_once('!') {
        return Some(dll);
    }
    Some(match name {
        "GetStdHandle"
        | "ReadFile"
        | "WriteFile"
        | "GetLastError"
        | "ExitProcess"
        | "GetConsoleMode"
        | "IsProcessorFeaturePresent"
        | "LoadLibraryExW"
        | "GetProcAddress"
        | "FreeLibrary"
        | "CreateThread"
        | "CreateEventA"
        | "SetEvent"
        | "WaitForSingleObject"
        | "GetModuleHandleW"
        | "GetProcessHeap"
        | "HeapAlloc"
        | "HeapFree"
        | "GlobalMemoryStatusEx"
        | "GetSystemTimes"
        | "lstrcmpiW"
        | "CloseHandle"
        | "MultiByteToWideChar"
        | "WideCharToMultiByte"
        | "CreateFileW"
        | "CreateDirectoryW"
        | "FindFirstFileW"
        | "FindNextFileW"
        | "FindClose"
        | "GetCommandLineW"
        | "VirtualAlloc"
        | "VirtualFree"
        | "VirtualQuery"
        | "AddVectoredExceptionHandler" => "KERNEL32.dll",
        "CreateCompressor" | "CreateDecompressor" | "Compress" | "Decompress"
        | "CloseCompressor" | "CloseDecompressor" => "cabinet.dll",
        _ if name.starts_with("WinHttp") => "winhttp.dll",
        "CredWriteW" | "CredReadW" | "CredFree" | "CredDeleteW" => "advapi32.dll",
        "InitCommonControlsEx"
        | "SetWindowSubclass"
        | "RemoveWindowSubclass"
        | "DefSubclassProc" => "comctl32.dll",
        "GetOpenFileNameW" | "GetSaveFileNameW" => "comdlg32.dll",
        "DragAcceptFiles" | "DragFinish" | "DragQueryFileW" | "Shell_NotifyIconW" => "shell32.dll",
        "D2D1CreateFactory" => "d2d1.dll",
        "DwmSetWindowAttribute" => "dwmapi.dll",
        "SetWindowTheme" => "uxtheme.dll",
        "CreateSolidBrush" | "DeleteObject" | "Ellipse" | "GetStockObject" | "LineTo"
        | "MoveToEx" | "Rectangle" | "SelectObject" | "SetBkColor" | "SetBkMode"
        | "SetDCBrushColor" | "SetDCPenColor" | "SetTextColor" => "gdi32.dll",
        "BeginPaint"
        | "CreateDialogIndirectParamW"
        | "DestroyWindow"
        | "DispatchMessageW"
        | "DrawFocusRect"
        | "DrawTextW"
        | "EndPaint"
        | "FillRect"
        | "GetClassNameW"
        | "GetClientRect"
        | "EnableWindow"
        | "GetDlgItem"
        | "GetDlgItemTextW"
        | "GetMessageW"
        | "GetWindowLongPtrW"
        | "GetWindowRect"
        | "GetWindowTextW"
        | "InvalidateRect"
        | "IsDialogMessageW"
        | "LoadIconW"
        | "LoadImageW"
        | "MapWindowPoints"
        | "MoveWindow"
        | "PostMessageW"
        | "SendDlgItemMessageW"
        | "SendMessageW"
        | "SetDlgItemTextW"
        | "SetForegroundWindow"
        | "SetProcessDpiAwarenessContext"
        | "SetTimer"
        | "SetWindowLongPtrW"
        | "SetWindowPos"
        | "ShowWindow"
        | "TranslateMessage" => "user32.dll",
        _ if name.starts_with("BCrypt") => "bcrypt.dll",
        _ => return None,
    })
}

pub const PAGE: u32 = 4096;
const HEADERS: usize = 512;

/// A relocated image. Positions are relative to its load address.
pub struct Image {
    /// Position, contents, size in memory and flags of each part.
    parts: Vec<(u32, Vec<u8>, u32, u32)>,
    entry: u32,
    /// The library, the function and the position of its pointer.
    pub imports: Vec<(String, String, u32)>,
    /// Positions of absolute addresses.
    absolute: Vec<u32>,
    directories: [(u32, u32); 16],
    /// Reachable public symbols.
    #[cfg(larp_jit)]
    names: Vec<(String, u32)>,
    pub size: u32,
    /// Address space for the stack. Windows commits it page by page.
    pub stack: u64,
}

pub fn link(objects: &[Object], entry: &str, elf: bool) -> Option<Image> {
    layout(
        objects,
        entry,
        if elf { Format::Elf } else { Format::Pe },
        false,
    )
}

pub const ARM_PAGE: u32 = 65536;
pub const MAC_PAGE: u32 = 16384;
pub fn arm(code: Object, linux: bool) -> Option<Image> {
    let common = Object::parse(include_bytes!("ir/arm.obj"))?;
    let (io, entry) = if linux {
        (&include_bytes!("ir/arm_linux.obj")[..], "linux_start")
    } else {
        (&include_bytes!("ir/arm_mac.obj")[..], "mac_start")
    };
    layout(
        &[code, common, Object::parse(io)?],
        entry,
        if linux { Format::Elf } else { Format::Mac },
        true,
    )
}

// ARM64 COFF carries the addend inside the instruction. ADRP always
// addresses 4 KiB pages, independently of the loader's page size.
fn relocate(ins: u32, kind: u16, here: u32, target: u32) -> Option<u32> {
    Some(match kind {
        3 => {
            let delta = target.wrapping_sub(here);
            if delta & 3 != 0 || !(-(1 << 27)..1 << 27).contains(&(delta as i32)) {
                return None;
            }
            ins | (delta >> 2 & 0x3ffffff)
        }
        4 => {
            let add = (ins >> 29 & 3) | (ins >> 3 & 0x1ffffc);
            let delta = ((target + add) >> 12).wrapping_sub(here >> 12);
            (ins & 0x9f00001f) | (delta & 3) << 29 | (delta & 0x1ffffc) << 3
        }
        6 | 7 => {
            let shift = if kind == 6 { 0 } else { ins >> 30 };
            let off = (target + (((ins >> 10) & 4095) << shift)) & 4095;
            if off & ((1 << shift) - 1) != 0 {
                return None;
            }
            (ins & !(4095 << 10)) | (off >> shift) << 10
        }
        _ => return None,
    })
}

pub fn mac_x64(mut code: Object) -> Option<Image> {
    code.symbols.push(Symbol {
        name: "start",
        section: Some(0),
        value: 0,
        public: true,
    });
    layout(
        &[code, Object::parse(include_bytes!("ir/mac.obj"))?],
        "mac_start",
        Format::Mac,
        false,
    )
}

enum Format {
    Pe,
    Elf,
    Mac,
}
fn layout(objects: &[Object], entry: &str, format: Format, arm: bool) -> Option<Image> {
    let mac = matches!(format, Format::Mac);
    let elf = matches!(format, Format::Elf);
    let page = if mac {
        MAC_PAGE
    } else if arm {
        ARM_PAGE
    } else {
        PAGE
    };
    let mut globals = HashMap::default();
    for (o, object) in objects.iter().enumerate() {
        for (i, s) in object.symbols.iter().enumerate() {
            if s.public && s.section.is_some() && globals.insert(s.name, (o, i)).is_some() {
                return None;
            }
        }
    }
    let resolve = |o: usize, i: u32| -> Option<(usize, usize)> {
        let s = objects[o].symbols.get(i as usize)?;
        if s.section.is_some() {
            Some((o, i as usize))
        } else {
            globals.get(s.name).copied()
        }
    };
    // Mark everything reachable. Unwind records follow the code they describe.
    let mut live: Vec<Vec<bool>> = objects
        .iter()
        .map(|o| vec![false; o.sections.len()])
        .collect();
    let mut imports: Vec<&str> = Vec::new();
    let start = *globals.get(entry)?;
    let mut pending = vec![(start.0, objects[start.0].symbols[start.1].section? as usize)];
    loop {
        while let Some((o, s)) = pending.pop() {
            if std::mem::replace(&mut live[o][s], true) {
                continue;
            }
            for r in &objects[o].sections[s].relocs {
                if let Some((o, i)) = resolve(o, r.symbol) {
                    pending.push((o, objects[o].symbols[i].section? as usize));
                } else {
                    let name = objects[o].symbols[r.symbol as usize]
                        .name
                        .strip_prefix("__imp_")?;
                    if !mac {
                        library(name)?;
                    }
                    if !imports.contains(&name) {
                        imports.push(name);
                    }
                }
            }
        }
        for (o, object) in objects.iter().enumerate() {
            for (s, section) in object.sections.iter().enumerate() {
                if section.pdata
                    && !live[o][s]
                    && let Some(r) = section.relocs.first()
                    && let Some((k, i)) = resolve(o, r.symbol)
                    && live[k][object_section(objects, k, i)?]
                {
                    pending.push((o, s));
                }
            }
        }
        if pending.is_empty() {
            break;
        }
    }

    // Place code, then constants with the import tables, then writable data.
    let group = |s: &Section| match s {
        _ if s.pdata => 1,
        _ if s.flags & CODE != 0 => 0,
        _ if s.flags & ZERO != 0 => 4,
        _ if s.flags & WRITE != 0 => 3,
        _ => 2,
    };
    let mut place: Vec<Vec<u32>> = objects.iter().map(|o| vec![0; o.sections.len()]).collect();
    let mut parts: Vec<(u32, Vec<u8>, u32, u32)> = Vec::new();
    let mut end = if elf {
        0
    } else if mac {
        2048
    } else {
        PAGE
    };
    let mut directories = [(0, 0); 16];
    let mut slots = HashMap::default();
    let mut table = Vec::new();
    for (groups, flags) in [(0..1, TEXT), (1..3, RDATA), (3..5, 0xc000_0040)] {
        if mac && flags != TEXT && flags != RDATA {
            end = end.next_multiple_of(page);
        }
        let base = end;
        let (mut data, mut size) = (Vec::new(), 0u64);
        if elf && flags == TEXT {
            size = crate::elf::HEADERS;
        }
        if mac && flags != TEXT && flags != RDATA {
            for &name in &imports {
                let at = base + size as u32;
                slots.insert(name, at);
                table.push(("/usr/lib/libSystem.B.dylib".into(), name.to_owned(), at));
                data.extend([0; 8]);
                size += 8;
            }
        }
        for g in groups {
            let from = size as u32;
            for (o, object) in objects.iter().enumerate() {
                for (s, section) in object.sections.iter().enumerate() {
                    if !live[o][s] || group(section) != g {
                        continue;
                    }
                    let start = u64::from(base);
                    size = (start + size).next_multiple_of(section.align.into()) - start;
                    place[o][s] = base + size as u32;
                    if g < 4 {
                        // Gaps between functions hold int3.
                        data.resize(size as usize, if g == 0 { 0xcc } else { 0 });
                        data.extend_from_slice(&section.data);
                    }
                    size += u64::from(section.size);
                    if size > 1 << 31 {
                        return None;
                    }
                }
            }
            if g == 1 && size as u32 > from {
                directories[3] = (base + from, size as u32 - from);
            }
        }
        if flags == RDATA && !mac {
            data.resize(data.len().next_multiple_of(8), 0);
            if imports.contains(&"CreateDialogIndirectParamW") {
                directories[2] = manifest(&mut data, base);
            }
            table = import_table(&mut data, base, &imports, &mut slots, &mut directories);
            // The loader may move any image that has a relocation directory.
            data.resize(data.len().next_multiple_of(4), 0);
            size = data.len() as u64;
        }
        if size != 0 {
            parts.push((base, data, size as u32, flags));
            // ELF maps a shared file page at distinct virtual pages for each mode.
            end = base + size as u32;
            end = if elf {
                end + page
            } else if mac && flags == TEXT {
                end.next_multiple_of(16)
            } else {
                end.next_multiple_of(page)
            };
        }
    }

    let mut absolute = Vec::new();
    for (o, object) in objects.iter().enumerate() {
        for (s, section) in object.sections.iter().enumerate() {
            if !live[o][s] {
                continue;
            }
            let base = place[o][s];
            let part = parts.iter_mut().find(|p| base >= p.0 && base < p.0 + p.2);
            let Some(part) = part else { continue };
            let from = (base - part.0) as usize;
            for r in &section.relocs {
                let target = match resolve(o, r.symbol) {
                    Some((k, i)) => {
                        let s = &objects[k].symbols[i];
                        place[k][s.section? as usize] + s.value
                    }
                    None => slots[&objects[o].symbols[r.symbol as usize].name[6..]],
                };
                let at = from + r.at as usize;
                let old = u32_at(&part.1, at)?;
                let here = base + r.at;
                if arm {
                    put(&mut part.1, at, relocate(old, r.kind, here, target)?);
                    continue;
                }
                match r.kind {
                    1 => {
                        // A preferred base of zero is fixed up at load time.
                        let old = u64::from_le_bytes(part.1.get(at..at + 8)?.try_into().ok()?);
                        let v = old.wrapping_add(BASE).wrapping_add(target.into());
                        part.1[at..at + 8].copy_from_slice(&v.to_le_bytes());
                        absolute.push(here);
                    }
                    3 => put(&mut part.1, at, old.wrapping_add(target)),
                    4..=9 => {
                        let next = here + 4 + u32::from(r.kind - 4);
                        put(&mut part.1, at, old.wrapping_add(target).wrapping_sub(next));
                    }
                    _ => return None,
                }
            }
        }
    }
    // The system searches unwind records by position.
    if directories[3].1 != 0 {
        let (at, n) = directories[3];
        let part = parts.iter_mut().find(|p| at >= p.0 && at < p.0 + p.2)?;
        let rows = &mut part.1[(at - part.0) as usize..][..n as usize];
        let old = rows.to_vec();
        let mut order = Vec::new();
        for (i, row) in old.as_chunks::<12>().0.iter().enumerate() {
            order.push((u64::from(u32_at(row, 0)?), i as u64));
        }
        crate::ir::arrange(&mut order);
        for (row, (_, i)) in rows.as_chunks_mut::<12>().0.iter_mut().zip(order) {
            row.copy_from_slice(&old[12 * i as usize..][..12]);
        }
    }
    #[cfg(larp_jit)]
    let names = globals
        .iter()
        .filter_map(|(name, (o, i))| {
            let s = &objects[*o].symbols[*i];
            let at = s.section? as usize;
            live[*o][at].then(|| ((*name).to_owned(), place[*o][at] + s.value))
        })
        .collect();
    let (o, i) = start;
    let s = &objects[o].symbols[i];
    Some(Image {
        parts,
        entry: place[o][s.section? as usize] + s.value,
        imports: table,
        absolute,
        directories,
        #[cfg(larp_jit)]
        names,
        size: end,
        stack: 1 << 20,
    })
}
pub const BASE: u64 = 0x1_4000_0000;

fn object_section(objects: &[Object], o: usize, i: usize) -> Option<usize> {
    objects[o].symbols[i].section.map(|s| s as usize)
}

// One RT_MANIFEST resource, with a directory each for type, name and language.
fn manifest(data: &mut Vec<u8>, base: u32) -> (u32, u32) {
    let xml = include_bytes!("../assets/ui.manifest");
    let start = data.len();
    let rva = base + start as u32;
    data.resize(start + 88, 0);
    for (i, key) in [24, 1, 0x409].into_iter().enumerate() {
        let at = start + 24 * i;
        data[at + 14] = 1;
        put(data, at + 16, key);
        let next = 24 * (i as u32 + 1);
        put(
            data,
            at + 20,
            if i == 2 { next } else { next | 0x8000_0000 },
        );
    }
    put(data, start + 72, rva + 88);
    put(data, start + 76, xml.len() as u32);
    data.extend(xml);
    let len = data.len() - start;
    data.resize(data.len().next_multiple_of(8), 0);
    (rva, len as u32)
}

fn import_table<'a>(
    data: &mut Vec<u8>,
    base: u32,
    names: &[&'a str],
    slots: &mut HashMap<&'a str, u32>,
    directories: &mut [(u32, u32); 16],
) -> Vec<(String, String, u32)> {
    let mut libraries: Vec<&str> = Vec::new();
    for dll in names.iter().filter_map(|n| library(n)) {
        if !libraries.contains(&dll) {
            libraries.push(dll);
        }
    }
    let mut out = Vec::new();
    if names.is_empty() {
        return out;
    }
    // Address slots, one list per library. The loader reads the names from
    // the slots themselves before it overwrites them.
    let first = data.len();
    let count = names.len() + libraries.len();
    let descriptors = first + 8 * count;
    data.resize(descriptors + 20 * (libraries.len() + 1), 0);
    directories[12] = (base + first as u32, 8 * count as u32);
    directories[1] = (base + descriptors as u32, 20 * (libraries.len() as u32 + 1));
    let mut slot = first;
    for (k, dll) in libraries.into_iter().enumerate() {
        put(data, descriptors + 20 * k + 16, base + slot as u32);
        let here = |n: &&&str| library(n) == Some(dll);
        for name in names.iter().filter(here) {
            data.resize(data.len().next_multiple_of(2), 0);
            let at = base + data.len() as u32;
            data.extend_from_slice(&[0, 0]);
            let plain = name.split_once('!').map_or(*name, |n| n.1);
            data.extend_from_slice(plain.as_bytes());
            data.push(0);
            put(data, slot, at);
            slots.insert(name, base + slot as u32);
            out.push((dll.to_owned(), plain.to_owned(), base + slot as u32));
            slot += 8;
        }
        slot += 8;
        let at = base + data.len() as u32;
        put(data, descriptors + 20 * k + 12, at);
        data.extend_from_slice(dll.as_bytes());
        data.push(0);
    }
    out
}

impl Image {
    /// A PE32+ file with a page of headers and up to three sections.
    pub fn file(mut self, gui: bool) -> Vec<u8> {
        // Position-independent code needs no fixups, but the loader only moves
        // images that carry a relocation block. An empty one is enough.
        let mut blocks: Vec<u8> = Vec::new();
        let mut pages: Vec<u32> = Vec::new();
        for page in 1..=self.size / PAGE {
            if self.absolute.iter().any(|a| a / PAGE == page) {
                pages.push(page);
            }
        }
        if pages.is_empty() {
            pages.push(1);
        }
        for page in pages {
            let mut rows: Vec<u16> = self
                .absolute
                .iter()
                .filter(|a| **a / PAGE == page)
                .map(|a| 0xa000 | (a % PAGE) as u16)
                .collect();
            rows.resize(rows.len().next_multiple_of(2).max(2), 0);
            blocks.extend((page * PAGE).to_le_bytes());
            blocks.extend((8 + 2 * rows.len() as u32).to_le_bytes());
            blocks.extend(rows.iter().flat_map(|r| r.to_le_bytes()));
        }
        let at = self.parts.iter().position(|p| p.3 == RDATA);
        let last = self
            .parts
            .last()
            .map_or(PAGE, |p| p.0 + p.2.next_multiple_of(PAGE));
        let k = at.unwrap_or_else(|| {
            self.parts.push((last, Vec::new(), 0, RDATA));
            self.parts.len() - 1
        });
        // Only grow into the rest of the last page of the constants.
        let part = &mut self.parts[k];
        let room = part.2.next_multiple_of(PAGE) - part.2;
        if (blocks.len() as u32) <= room || part.2 == 0 {
            part.1.resize(part.2 as usize, 0);
            self.directories[5] = (part.0 + part.2, blocks.len() as u32);
            part.1.extend(blocks);
            part.2 = part.1.len() as u32;
        } else {
            self.directories[5] = (last, blocks.len() as u32);
            let n = blocks.len() as u32;
            self.parts.push((last, blocks, n, 0x4200_0040));
        }
        self.size = self
            .parts
            .iter()
            .map(|p| p.0 + p.2.next_multiple_of(PAGE))
            .max()
            .unwrap();

        let mut f = vec![0; HEADERS];
        f[..2].copy_from_slice(b"MZ");
        put(&mut f, 60, 64);
        f[64..68].copy_from_slice(b"PE\0\0");
        let word = |f: &mut [u8], i: usize, v: u16| f[i..i + 2].copy_from_slice(&v.to_le_bytes());
        for (i, v) in [
            (68, 0x8664),
            (70, self.parts.len() as u16),
            (84, 240),
            (86, 0x22),
        ] {
            word(&mut f, i, v);
        }
        let h = 88;
        let subsystem = if gui { 2 } else { 3 };
        for (i, v) in [(0, 0x20b), (40, 6), (48, 6), (68, subsystem), (70, 0x8160)] {
            word(&mut f, h + i, v);
        }
        f[h + 24..h + 32].copy_from_slice(&BASE.to_le_bytes());
        let raw = |p: &(u32, Vec<u8>, u32, u32)| p.1.len().next_multiple_of(512) as u32;
        let code = raw(&self.parts[0]);
        let data: u32 = self.parts[1..].iter().map(raw).sum();
        for (i, v) in [
            (4, code),
            (8, data),
            (16, self.entry),
            (20, PAGE),
            (32, PAGE),
            (36, 512),
            (56, self.size),
            (60, HEADERS as u32),
            (72, self.stack as u32),
            (76, (self.stack >> 32) as u32),
            (80, 4096),
            (88, 1 << 20),
            (96, 4096),
            (108, 16),
        ] {
            put(&mut f, h + i, v);
        }
        for (i, (rva, size)) in self.directories.iter().enumerate() {
            put(&mut f, h + 112 + 8 * i, *rva);
            put(&mut f, h + 116 + 8 * i, *size);
        }
        for (i, p) in self.parts.iter().enumerate() {
            let s = 328 + 40 * i;
            let name: &[u8] = match p.3 {
                TEXT => b".text",
                RDATA => b".rdata",
                0x4200_0040 => b".reloc",
                _ => b".data",
            };
            f[s..s + name.len()].copy_from_slice(name);
            let n = raw(p);
            let at = if n == 0 { 0 } else { f.len() as u32 };
            for (k, v) in [(8, p.2), (12, p.0), (16, n), (20, at), (36, p.3)] {
                put(&mut f, s + k, v);
            }
            f.extend_from_slice(&p.1);
            f.resize(f.len().next_multiple_of(512), 0);
        }
        f
    }

    /// Parts in load order: position, contents, size in memory and flags.
    pub fn parts(&self) -> &[(u32, Vec<u8>, u32, u32)] {
        &self.parts
    }
    pub fn entry(&self) -> u32 {
        self.entry
    }
    #[cfg(larp_jit)]
    pub fn absolute(&self) -> &[u32] {
        &self.absolute
    }
    #[cfg(larp_jit)]
    pub fn find(&self, name: &str) -> Option<u32> {
        self.names.iter().find(|n| n.0 == name).map(|n| n.1)
    }
}
