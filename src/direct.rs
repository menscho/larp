//! Closed programs need just a write loop and an exit.
use crate::link::{self, Object, REL32, Reloc, Section, Symbol};

pub fn image(out: &[u8], status: i32) -> Vec<u8> {
    let n = out.len() as u32;
    let mut relocs = Vec::new();
    let mut relative = |c: &mut Vec<u8>, op: &[u8], symbol| {
        c.extend(op);
        relocs.push(Reloc {
            at: c.len() as u32,
            symbol,
            kind: REL32,
        });
        c.extend([0; 4]);
    };
    let exit = |c: &mut Vec<u8>, status: i32| {
        c.push(0xb9);
        c.extend(status.to_le_bytes());
        c.extend([0xff, 0x15, 0, 0, 0, 0]);
        Reloc {
            at: c.len() as u32 - 4,
            symbol: 3,
            kind: REL32,
        }
    };
    let mut c = vec![0x48, 0x83, 0xec, 72]; // sub rsp,72 (shadow, fifth arg, locals, alignment)
    if n != 0 {
        c.extend([0xb9, 0xf5, 0xff, 0xff, 0xff]); // STD_OUTPUT_HANDLE
        relative(&mut c, &[0xff, 0x15], 1);
        c.extend([0x48, 0x89, 0x44, 0x24, 56]); // save handle
        relative(&mut c, &[0x48, 0x8d, 0x05], 0);
        c.extend([0x48, 0x89, 0x44, 0x24, 40, 0xc7, 0x44, 0x24, 48]);
        c.extend(n.to_le_bytes());
        let again = c.len();
        c.extend([
            0x48, 0x8b, 0x4c, 0x24, 56, // rcx=handle
            0x48, 0x8b, 0x54, 0x24, 40, // rdx=cursor
            0x44, 0x8b, 0x44, 0x24, 48, // r8d=remaining
            0x4c, 0x8d, 0x4c, 0x24, 64, // r9=&written
            0x48, 0xc7, 0x44, 0x24, 32, 0, 0, 0, 0,
        ]);
        relative(&mut c, &[0xff, 0x15], 2); // WriteFile
        c.extend([0x85, 0xc0, 0x74, 0]);
        let error = c.len() - 1;
        c.extend([0x8b, 0x44, 0x24, 64, 0x85, 0xc0, 0x74, 0]);
        let zero = c.len() - 1;
        c.extend([
            0x48, 0x01, 0x44, 0x24, 40, // cursor += written
            0x29, 0x44, 0x24, 48, 0x75,
        ]); // remaining -= written
        c.push((again as isize - c.len() as isize - 1) as u8);
        relocs.push(exit(&mut c, status));
        for at in [error, zero] {
            c[at] = (c.len() - at - 1) as u8;
        }
        relocs.push(exit(&mut c, 102));
    } else {
        relocs.push(exit(&mut c, status));
    }
    let mut code = Section::new(link::TEXT, c, 16);
    code.relocs = relocs;
    let end = code.size;
    let mut object = Object::default();
    object
        .sections
        .extend([code, Section::new(link::RDATA, out, 1)]);
    for (name, section) in [
        ("", Some(1)),
        ("__imp_GetStdHandle", None),
        ("__imp_WriteFile", None),
        ("__imp_ExitProcess", None),
    ] {
        object.symbols.push(Symbol {
            name,
            section,
            value: 0,
            public: false,
        });
    }
    object.entry(end, 72);
    link::link(&[object], "start", false).unwrap().file(false)
}
