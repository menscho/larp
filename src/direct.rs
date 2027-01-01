//! Windows x64 COFF/PE writer for closed constant-output programs.
//! Position independent code, separate RX/R pages and standard x64 unwind data.
const TEXT: u32 = 0x1000;
const DATA: u32 = 0x2000;
const PAYLOAD: usize = 256;
fn word(buf: &mut [u8], off: usize, n: u16) {
    buf[off..off + 2].copy_from_slice(&n.to_le_bytes());
}
fn put(buf: &mut [u8], off: usize, n: u32) {
    buf[off..off + 4].copy_from_slice(&n.to_le_bytes());
}
fn relative(c: &mut Vec<u8>, op: &[u8], address: u32) {
    c.extend(op);
    c.extend((address - (TEXT + c.len() as u32 + 4)).to_le_bytes());
}
fn exit(c: &mut Vec<u8>, status: i32) {
    c.push(0xb9);
    c.extend(status.to_le_bytes());
    relative(c, &[0xff, 0x15], DATA + 88); // ExitProcess
}
fn code(n: u32, status: i32) -> Vec<u8> {
    let mut c = vec![0x48, 0x83, 0xec, 72]; // sub rsp,72 (shadow, fifth arg, locals, alignment)
    if n != 0 {
        c.extend([0xb9, 0xf5, 0xff, 0xff, 0xff]); // STD_OUTPUT_HANDLE
        relative(&mut c, &[0xff, 0x15], DATA + 72);
        c.extend([0x48, 0x89, 0x44, 0x24, 56]); // save handle
        relative(&mut c, &[0x48, 0x8d, 0x05], DATA + PAYLOAD as u32);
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
        relative(&mut c, &[0xff, 0x15], DATA + 80); // WriteFile
        c.extend([0x85, 0xc0, 0x74, 0]);
        let error = c.len() - 1;
        c.extend([0x8b, 0x44, 0x24, 64, 0x85, 0xc0, 0x74, 0]);
        let zero = c.len() - 1;
        c.extend([
            0x48, 0x01, 0x44, 0x24, 40, // cursor += written
            0x29, 0x44, 0x24, 48, 0x75,
        ]); // remaining -= written
        c.push((again as isize - c.len() as isize - 1) as u8);
        exit(&mut c, status);
        for at in [error, zero] {
            c[at] = (c.len() - at - 1) as u8;
        }
        exit(&mut c, 102);
    } else {
        exit(&mut c, status);
    }
    c
}
pub fn image(out: &[u8], status: i32) -> Vec<u8> {
    let code = code(out.len() as u32, status);
    let used = PAYLOAD + out.len();
    let raw = used.next_multiple_of(512);
    let mut file = vec![0; 1024 + raw];
    file[..2].copy_from_slice(b"MZ");
    put(&mut file, 60, 64);
    file[64..68].copy_from_slice(b"PE\0\0");
    for (off, n) in [(68, 0x8664), (70, 2), (84, 240), (86, 0x22)] {
        word(&mut file, off, n);
    }
    let h = &mut file[88..328];
    for (off, n) in [(0, 0x20b), (40, 6), (48, 6), (68, 3), (70, 0x8160)] {
        word(h, off, n);
    }
    h[24..32].copy_from_slice(&0x140000000u64.to_le_bytes());
    for (off, n) in [
        (4, 512),
        (8, raw as u32),
        (16, TEXT),
        (20, TEXT),
        (32, 4096),
        (36, 512),
        (56, DATA + used.next_multiple_of(4096) as u32),
        (60, 512),
        (72, 1 << 20),
        (80, 4096),
        (88, 1 << 20),
        (96, 4096),
        (108, 16),
    ] {
        put(h, off, n);
    }
    for (id, rva, size) in [
        (1, 0, 40),
        (3, 184, 12),
        (5, 208, 12),
        (6, 224, 28),
        (12, 72, 32),
    ] {
        put(h, 112 + 8 * id, DATA + rva);
        put(h, 116 + 8 * id, size);
    }
    for (at, name, n, rva, size, ptr, flags) in [
        (
            328,
            b".text".as_slice(),
            code.len(),
            TEXT,
            512,
            512,
            0x60000020,
        ),
        (368, b".rdata".as_slice(), used, DATA, raw, 1024, 0x40000040),
    ] {
        file[at..at + name.len()].copy_from_slice(name);
        for (off, v) in [
            (8, n as u32),
            (12, rva),
            (16, size as u32),
            (20, ptr),
            (36, flags),
        ] {
            put(&mut file, at + off, v);
        }
    }
    file[512..512 + code.len()].copy_from_slice(&code);
    let d = &mut file[1024..];
    put(d, 0, DATA + 40);
    put(d, 12, DATA + 104);
    put(d, 16, DATA + 72);
    d[104..116].copy_from_slice(b"KERNEL32.dll");
    for (idx, offset, name) in [
        (0, 120, b"GetStdHandle".as_slice()),
        (1, 136, b"WriteFile".as_slice()),
        (2, 152, b"ExitProcess".as_slice()),
    ] {
        put(d, 40 + idx * 8, DATA + offset as u32);
        put(d, 72 + idx * 8, DATA + offset as u32);
        d[offset + 2..offset + 2 + name.len()].copy_from_slice(name);
    }
    put(d, 184, TEXT);
    put(d, 188, TEXT + code.len() as u32);
    put(d, 192, DATA + 196);
    d[196..202].copy_from_slice(&[1, 4, 1, 0, 4, 0x82]); // UWOP_ALLOC_SMALL
    put(d, 208, TEXT);
    put(d, 212, 12); // ABSOLUTE padding, no absolute addresses
    put(d, 236, 16); // IMAGE_DEBUG_TYPE_REPRO
    d[PAYLOAD..used].copy_from_slice(out);
    file
}
